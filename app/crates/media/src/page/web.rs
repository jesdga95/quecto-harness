//! One locked-down `WKWebView`. The page in it has no storage that outlives the
//! view, no handler to message the app, no network, no new windows, no
//! navigation and no permissions.

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    ptr::{self, NonNull},
    rc::Rc,
};

use anyhow::{Result, bail};
use block2::{DynBlock, RcBlock};
use futures::channel::oneshot;
use objc2::{
    DefinedClass as _, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::NSImage;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSArray, NSError, NSPoint, NSRect, NSSet, NSSize, NSString, NSURL};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore,
};

use super::gate::{Gate, Verdict};

/// The memory a page's process may hold before it is stopped.
pub(crate) const MEMORY_LIMIT: u64 = 1 << 30;

/// Every load but the schemes that stay inside the document.
const RULES: &str = r#"[
  {"trigger":{"url-filter":".*"},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}},
  {"trigger":{"url-filter":"^about:"},"action":{"type":"ignore-previous-rules"}}
]"#;

/// Removes the peer connection and transport objects from every frame.
const NO_PEERS: &str = "for (const name of ['RTCPeerConnection','webkitRTCPeerConnection','RTCDataChannel',\
    'WebTransport']) { try { Object.defineProperty(window, name, { value: undefined }); } catch {} }";

/// The policy stops the page's frame from leaving without telling the app, so
/// the host document notes it for the app to ask about.
const NOTE_BLOCKED: &str = "document.addEventListener('securitypolicyviolation', e => { \
    if (/^(frame|child|default)-src/.test(e.effectiveDirective)) window.quectoLeft = true; });";

/// What a web view reports to the element that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Loaded,
    /// A navigation or a new window was refused.
    Left(String),
    /// The page's process ended.
    Died,
    /// The colour at the page's top right corner, as `0xRRGGBB`.
    Colour(u32),
}

type Sink = Rc<dyn Fn(Event)>;

struct Ivars {
    gate: RefCell<Gate>,
    sink: RefCell<Option<Sink>>,
}

impl Ivars {
    fn send(&self, event: Event) {
        let sink = self.sink.borrow().clone();
        if let Some(sink) = sink {
            sink(event);
        }
    }
}

/// `WKNavigationTypeReload`.
const RELOAD: isize = 3;
const CANCEL: isize = 0;
const ALLOW: isize = 1;
const DENY: isize = 2;

unsafe fn url_of(action: &AnyObject) -> String {
    unsafe {
        let request: Retained<AnyObject> = msg_send![action, request];
        let url: Option<Retained<NSURL>> = msg_send![&*request, URL];
        url.and_then(|u| u.absoluteString())
            .map(|s| s.to_string())
            .unwrap_or_default()
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "QuectoPageGuard"]
    #[ivars = Ivars]
    struct Guard;

    impl Guard {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(&self, _: &AnyObject, action: &AnyObject, handler: &DynBlock<dyn Fn(isize)>) {
            // SAFETY: `action` is a `WKNavigationAction`.
            let (url, main, download) = unsafe {
                let frame: Option<Retained<AnyObject>> = msg_send![action, targetFrame];
                let main: bool = match &frame {
                    Some(frame) => msg_send![&**frame, isMainFrame],
                    None => true,
                };
                let download: bool = msg_send![action, shouldPerformDownload];
                (url_of(action), main, download || frame.is_none())
            };
            // SAFETY: `action` is a `WKNavigationAction`.
            let kind: isize = unsafe { msg_send![action, navigationType] };
            let verdict = self
                .ivars()
                .gate
                .borrow_mut()
                .decide(main, &url, download, kind == RELOAD);
            let allow = verdict != Verdict::Refuse;
            handler.call((if allow { ALLOW } else { CANCEL },));
            if !allow {
                self.ivars().send(Event::Left(url));
            }
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn respond(&self, _: &AnyObject, response: &AnyObject, handler: &DynBlock<dyn Fn(isize)>) {
            // SAFETY: `response` is a `WKNavigationResponse`.
            let shown: bool = unsafe { msg_send![response, canShowMIMEType] };
            handler.call((if shown { ALLOW } else { CANCEL },));
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _: &AnyObject, _: Option<&AnyObject>) {
            self.ivars().send(Event::Loaded);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn terminated(&self, _: &AnyObject) {
            self.ivars().send(Event::Died);
        }

        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            action: &AnyObject,
            _: &AnyObject,
        ) -> Option<Retained<AnyObject>> {
            // SAFETY: `action` is a `WKNavigationAction`.
            let url = unsafe { url_of(action) };
            self.ivars().send(Event::Left(url));
            None
        }

        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn capture(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            _: &AnyObject,
            _: isize,
            handler: &DynBlock<dyn Fn(isize)>,
        ) {
            handler.call((DENY,));
        }

        #[unsafe(method(webView:requestDeviceOrientationAndMotionPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn motion(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            _: &AnyObject,
            handler: &DynBlock<dyn Fn(isize)>,
        ) {
            handler.call((DENY,));
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(
            &self,
            _: &AnyObject,
            _: &AnyObject,
            _: &AnyObject,
            handler: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            handler.call((ptr::null_mut(),));
        }
    }
);

define_class!(
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[name = "QuectoPageWebView"]
    struct PageWebView;

    impl PageWebView {
        // Files dropped on the page would be readable by it.
        #[unsafe(method(registerForDraggedTypes:))]
        fn register_dragged(&self, _: &AnyObject) {}

        /// Leaves copying as the only thing the page's menu offers.
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &AnyObject, _: &AnyObject) {
            // SAFETY: `menu` is an `NSMenu` and its items are `NSMenuItem`s.
            unsafe {
                let count: isize = msg_send![menu, numberOfItems];
                for index in (0..count).rev() {
                    let item: Retained<AnyObject> = msg_send![menu, itemAtIndex: index];
                    let id: Option<Retained<NSString>> = msg_send![&*item, identifier];
                    if id.is_none_or(|id| id.to_string() != "WKMenuItemIdentifierCopy") {
                        let _: () = msg_send![menu, removeItemAtIndex: index];
                    }
                }
            }
        }
    }
);

#[derive(Default)]
enum Rules {
    #[default]
    Absent,
    Compiling(Vec<oneshot::Sender<Result<(), String>>>),
    Ready(Retained<WKContentRuleList>),
}

thread_local! {
    static STORE: RefCell<Rules> = RefCell::default();
}

/// Compiles the blocking rules, once. No page loads before they are ready.
pub(crate) fn rules(_: MainThreadMarker) -> oneshot::Receiver<Result<(), String>> {
    let (tx, rx) = oneshot::channel();
    let start = STORE.with_borrow_mut(|state| match state {
        Rules::Ready(_) => {
            tx.send(Ok(())).ok();
            false
        }
        Rules::Compiling(waiting) => {
            waiting.push(tx);
            false
        }
        Rules::Absent => {
            *state = Rules::Compiling(vec![tx]);
            true
        }
    });
    if start {
        let done = RcBlock::new(|list: *mut WKContentRuleList, error: *mut NSError| {
            // SAFETY: WebKit passes live objects or null.
            let (list, error) = unsafe { (Retained::retain(list), Retained::retain(error)) };
            let (next, result) = match list {
                Some(list) => (Rules::Ready(list), Ok(())),
                None => (
                    Rules::Absent,
                    Err(error.map_or_else(
                        || "The page could not be isolated.".to_string(),
                        |e| {
                            format!(
                                "The page could not be isolated: {}",
                                e.localizedDescription()
                            )
                        },
                    )),
                ),
            };
            if let Rules::Compiling(waiting) = STORE.replace(next) {
                for tx in waiting {
                    tx.send(result.clone()).ok();
                }
            }
        });
        let dir = std::env::temp_dir().join("quecto-harness-webrules");
        let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
        // SAFETY: Called on the main thread with a directory URL and valid JSON.
        unsafe {
            let store: Option<Retained<WKContentRuleListStore>> = msg_send![
                objc2::class!(WKContentRuleListStore),
                storeWithURL: &*url
            ];
            if let Some(store) = store {
                store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                    Some(&NSString::from_str("block-all")),
                    Some(&NSString::from_str(RULES)),
                    Some(&done),
                );
            } else {
                done.call((ptr::null_mut(), ptr::null_mut()));
            }
        }
    }
    rx
}

/// Turns off a private boolean setting, and says whether it exists.
macro_rules! switch_off {
    ($object:expr, $setter:ident) => {{
        let responds: bool = msg_send![$object, respondsToSelector: sel!($setter:)];
        if responds {
            let _: () = msg_send![$object, $setter: false];
        }
        responds
    }};
}

/// Lets the page animate at the display's rate. WebKit holds it to 60 frames a
/// second otherwise.
unsafe fn full_frame_rate(preferences: &AnyObject) {
    unsafe {
        let class = objc2::class!(WKPreferences);
        let listed: bool = msg_send![class, respondsToSelector: sel!(_features)];
        let settable: bool =
            msg_send![preferences, respondsToSelector: sel!(_setEnabled:forFeature:)];
        if !(listed && settable) {
            return;
        }
        let features: Retained<NSArray<AnyObject>> = msg_send![class, _features];
        for feature in features {
            let key: Retained<NSString> = msg_send![&*feature, key];
            if key.to_string() == "PreferPageRenderingUpdatesNear60FPSEnabled" {
                let _: () = msg_send![preferences, _setEnabled: false, forFeature: &*feature];
            }
        }
    }
}

pub(crate) struct Web {
    view: Retained<PageWebView>,
    guard: Retained<Guard>,
    zoom: Cell<f32>,
}

impl Web {
    /// Needs the rules from [`rules`]. Without `scripts` the document runs none
    /// of its own.
    pub(crate) fn new(mtm: MainThreadMarker, scripts: bool, sink: Sink) -> Result<Self> {
        let Some(list) = STORE.with_borrow(|state| match state {
            Rules::Ready(list) => Some(list.clone()),
            _ => None,
        }) else {
            bail!("The page could not be isolated.");
        };
        // SAFETY: Every message is to a WebKit object on the main thread, with
        // the types its declaration gives. Private selectors are checked first.
        unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            if !scripts {
                let page: Retained<AnyObject> = msg_send![&*config, defaultWebpagePreferences];
                let _: () = msg_send![&*page, setAllowsContentJavaScript: false];
            }
            let preferences = config.preferences();
            let _: () = msg_send![&*preferences, setJavaScriptCanOpenWindowsAutomatically: false];
            let _: () = msg_send![&*preferences, setElementFullscreenEnabled: false];
            if !switch_off!(&*preferences, _setPeerConnectionEnabled) {
                bail!("This macOS version cannot turn off peer connections, so pages do not run.");
            }
            switch_off!(&*preferences, _setMediaDevicesEnabled);
            switch_off!(&*preferences, _setDOMPasteAllowed);
            switch_off!(&*preferences, _setJavaScriptCanAccessClipboard);
            switch_off!(&*preferences, _setNotificationsEnabled);
            switch_off!(&*preferences, _setDNSPrefetchingEnabled);
            switch_off!(&*config, _setLoadsFromNetwork);
            full_frame_rate(&preferences);
            let responds: bool =
                msg_send![&*config, respondsToSelector: sel!(_setAllowedNetworkHosts:)];
            if responds {
                let none = NSSet::<NSString>::new();
                let _: () = msg_send![&*config, _setAllowedNetworkHosts: &*none];
            }
            let _: () = msg_send![&*config, setAllowsAirPlayForMediaPlayback: false];
            // Every media type needs a press to play.
            let _: () =
                msg_send![&*config, setMediaTypesRequiringUserActionForPlayback: usize::MAX];
            let content = config.userContentController();
            content.addContentRuleList(&list);
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(NO_PEERS),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
            );
            content.addUserScript(&script);
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(mtm),
                &NSString::from_str(NOTE_BLOCKED),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
            );
            content.addUserScript(&script);

            let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(1., 1.));
            let view: Retained<PageWebView> = msg_send![
                PageWebView::alloc(mtm),
                initWithFrame: frame,
                configuration: &*config
            ];
            let guard = Guard::alloc(mtm).set_ivars(Ivars {
                gate: RefCell::default(),
                sink: RefCell::new(Some(sink)),
            });
            let guard: Retained<Guard> = msg_send![super(guard), init];
            let _: () = msg_send![&*view, setNavigationDelegate: &*guard];
            let _: () = msg_send![&*view, setUIDelegate: &*guard];
            let _: () = msg_send![&*view, setAllowsBackForwardNavigationGestures: false];
            let _: () = msg_send![&*view, setAllowsLinkPreview: false];
            let _: () = msg_send![&*view, setAllowsMagnification: false];
            // With no fill of its own the view lets the window's colour through
            // where the page has not yet been drawn at a new size.
            if msg_send![&*view, respondsToSelector: sel!(_setDrawsBackground:)] {
                let _: () = msg_send![&*view, _setDrawsBackground: false];
            }
            Ok(Self {
                view,
                guard,
                zoom: Cell::new(1.0),
            })
        }
    }

    /// The `NSView` to attach to a window.
    pub(crate) fn view(&self) -> NonNull<c_void> {
        NonNull::from(&*self.view).cast()
    }

    pub(crate) fn load(&self, html: &str) {
        self.guard.ivars().gate.borrow_mut().arm();
        // SAFETY: A live web view on the main thread. With no base URL the
        // document is `about:blank`, with no access to files.
        unsafe {
            let _: *mut AnyObject = msg_send![
                &*self.view,
                loadHTMLString: &*NSString::from_str(html),
                baseURL: ptr::null::<NSURL>()
            ];
        }
    }

    /// Runs a script of the app's own in the host document.
    pub(crate) fn eval(&self, script: &str) {
        // SAFETY: A live web view on the main thread, with no completion.
        unsafe {
            self.view
                .evaluateJavaScript_completionHandler(&NSString::from_str(script), None);
        }
    }

    /// Runs a script in the host document and hands back its value as text.
    pub(crate) fn query(&self, script: &str, done: impl Fn(String) + 'static) {
        let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            // SAFETY: WebKit passes live objects or null.
            let text = unsafe {
                match (value.as_ref(), error.as_ref()) {
                    (Some(value), _) => {
                        let s: Retained<NSString> = msg_send![value, description];
                        s.to_string()
                    }
                    (None, Some(error)) => format!("error: {}", error.localizedDescription()),
                    (None, None) => "null".to_string(),
                }
            };
            done(text);
        });
        // SAFETY: A live web view on the main thread.
        unsafe {
            self.view
                .evaluateJavaScript_completionHandler(&NSString::from_str(script), Some(&done));
        }
    }

    pub(crate) fn set_zoom(&self, zoom: f32) {
        if self.zoom.replace(zoom) != zoom {
            // SAFETY: A live web view on the main thread.
            unsafe { self.view.setPageZoom(zoom as f64) };
        }
    }

    /// The page's process, or 0 before it has one.
    pub(crate) fn pid(&self) -> i32 {
        // SAFETY: The selector is checked first and returns a `pid_t`.
        unsafe {
            let responds: bool =
                msg_send![&*self.view, respondsToSelector: sel!(_webProcessIdentifier)];
            if responds {
                msg_send![&*self.view, _webProcessIdentifier]
            } else {
                0
            }
        }
    }

    /// The memory the page's process holds.
    pub(crate) fn footprint(&self) -> Option<u64> {
        footprint(self.pid())
    }

    /// Reports [`Event::Left`] if the policy has stopped a navigation.
    pub(crate) fn ask_left(&self) {
        let sink = self.guard.ivars().sink.borrow().clone();
        self.query("window.quectoLeft === true", move |answer| {
            if answer == "1"
                && let Some(sink) = &sink
            {
                sink(Event::Left(String::new()));
            }
        });
    }

    /// Reports [`Event::Colour`] from a picture of one point of the page.
    pub(crate) fn ask_colour(&self) {
        let sink = self.guard.ivars().sink.borrow().clone();
        let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: WebKit passes a live image or null.
            let image = unsafe { image.as_ref() }.and_then(|image| unsafe {
                image.CGImageForProposedRect_context_hints(ptr::null_mut(), None, None)
            });
            let (Some(image), Some(sink)) = (image, &sink) else {
                return;
            };
            let one = crate::bitmap::picture(1, 1, |context| {
                let all = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0));
                CGContext::draw_image(Some(context), all, Some(&image));
            });
            if let Ok(one) = one
                && let Some([b, g, r, _]) = one.as_bytes(0).and_then(|p| p.first_chunk())
            {
                sink(Event::Colour(u32::from_be_bytes([0, *r, *g, *b])));
            }
        });
        let size = self.view.frame().size;
        if size.width < 4.0 || size.height < 4.0 {
            return;
        }
        // SAFETY: A new configuration for a live web view on the main thread.
        unsafe {
            let config: Retained<AnyObject> =
                msg_send![objc2::class!(WKSnapshotConfiguration), new];
            let corner = NSRect::new(NSPoint::new(size.width - 2.0, 2.0), NSSize::new(1.0, 1.0));
            let _: () = msg_send![&*config, setRect: corner];
            let _: () = msg_send![
                &*self.view,
                takeSnapshotWithConfiguration: &*config,
                completionHandler: &*done
            ];
        }
    }

    /// Ends the page's process, so that a script that never returns stops too.
    /// WebKit's own request leaves a busy process running, so it is signalled.
    pub(crate) fn kill(&self) {
        // Read as it is signalled, so that it can only be this view's process.
        let pid = self.pid();
        // SAFETY: The pid is the view's own, and the selector is checked.
        unsafe {
            if pid > 0 {
                libc::kill(pid, libc::SIGKILL);
            }
            let responds: bool =
                msg_send![&*self.view, respondsToSelector: sel!(_killWebContentProcess)];
            if responds {
                let _: () = msg_send![&*self.view, _killWebContentProcess];
            }
        }
    }
}

/// The physical memory of a process, as Activity Monitor counts it.
pub(crate) fn footprint(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    // SAFETY: The struct is plain data and matches the flavour asked for.
    unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let ok = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&raw mut info).cast());
        (ok == 0).then_some(info.ri_phys_footprint)
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        self.guard.ivars().sink.borrow_mut().take();
        // SAFETY: A live web view on the main thread.
        unsafe {
            let _: () = msg_send![&*self.view, setNavigationDelegate: ptr::null::<AnyObject>()];
            let _: () = msg_send![&*self.view, setUIDelegate: ptr::null::<AnyObject>()];
            let _: () = msg_send![&*self.view, stopLoading];
        }
        self.kill();
    }
}
