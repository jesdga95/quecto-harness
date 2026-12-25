//! Opens a real window holding the native views and checks layering, scrolling,
//! clipping, focus, teardown, and hostile pages against loopback listeners.
//! `gate <output dir> <video dir> <step> ...`, with the steps control, hostile,
//! hostile-raw, pressed, hostile-video, layout, loop, memory and media.

use std::{
    cell::RefCell,
    io::{Read as _, Write as _},
    net::{TcpListener, UdpSocket},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, AsyncApp, Context, Corners, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, MouseButton, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, WindowBounds, WindowHandle, WindowOptions, actions,
    div, point, prelude::FluentBuilder as _, px, size,
};
use media::{Drawing, Frame, PageView, PdfView, VideoView};
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_core_foundation::CGPoint;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};
use theme::ActiveTheme as _;
use ui::{Dialog, Placement, Popover};

actions!(gate, [Reserved, Plain]);

const RADIUS: f32 = 16.0;

enum Content {
    None,
    Page(Entity<PageView>),
    Pair(Entity<PageView>, Entity<PageView>),
    Pdf(Entity<PdfView>),
    Video(Entity<VideoView>),
    Drawing(Entity<Drawing>),
}

struct Gate {
    content: Content,
    dock_width: f32,
    popover: bool,
    dialog: bool,
    focus: FocusHandle,
    typed: String,
    reserved: usize,
    plain: usize,
    popover_clicks: usize,
    frames: usize,
}

impl Render for Gate {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        let t = cx.theme();
        let (page, surface, text, accent) = (t.page, t.surface_2, t.text, t.accent);
        let content = match &self.content {
            Content::None => None,
            Content::Page(e) => Some(e.clone().into_any_element()),
            Content::Pair(a, b) => Some(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().child(a.clone()))
                    .child(div().flex_1().child(b.clone()))
                    .into_any_element(),
            ),
            Content::Pdf(e) => Some(e.clone().into_any_element()),
            Content::Video(e) => Some(e.clone().into_any_element()),
            Content::Drawing(e) => Some(e.clone().into_any_element()),
        };
        div()
            .size_full()
            .flex()
            .bg(page)
            .text_color(text)
            .text_size(px(14.0))
            .on_action(cx.listener(|this, _: &Reserved, _, cx| {
                this.reserved += 1;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Plain, _, cx| {
                this.plain += 1;
                cx.notify();
            }))
            .child(
                div()
                    .id("left")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if let Some(c) = &e.keystroke.key_char {
                            this.typed.push_str(c);
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
                    )
                    .flex_1()
                    .h_full()
                    .p(px(16.0))
                    .child("GPUI side")
                    .child(format!("typed: {}", self.typed))
                    .child(format!("reserved {} plain {}", self.reserved, self.plain)),
            )
            .child(
                div()
                    .flex_none()
                    .relative()
                    .w(px(self.dock_width))
                    .h_full()
                    .p(px(12.0))
                    .child(
                        div()
                            .size_full()
                            .relative()
                            .rounded(px(RADIUS))
                            .bg(surface)
                            .children(content),
                    ),
            )
            // Opens downwards from near the window's top, over the page.
            .child(
                div().absolute().top(px(4.0)).left(px(420.0)).child(
                    Popover::new(
                        "pop",
                        div().w(px(100.0)).h(px(24.0)).bg(surface).child("anchor"),
                    )
                    .open(self.popover)
                    .placement(Placement::Down)
                    .width(280.0)
                    .child(
                        div()
                            .id("pop-row")
                            .h(px(160.0))
                            .bg(accent)
                            .child("A GPUI popover over the page")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.popover_clicks += 1;
                                cx.notify();
                            })),
                    ),
                ),
            )
            .when(self.dialog, |d| {
                let this = cx.entity();
                d.child(
                    Dialog::new("dialog", "Gate", move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.dialog = false;
                            cx.notify();
                        });
                    })
                    .width(460.0)
                    .height(240.0)
                    .child(div().p(px(20.0)).child("A GPUI dialog over the page")),
                )
            })
    }
}

#[derive(Default)]
struct Hits {
    tcp: Vec<String>,
    udp: usize,
}

struct Listeners {
    tcp: u16,
    udp: u16,
    hits: Arc<Mutex<Hits>>,
}

fn listen() -> Listeners {
    let hits = Arc::new(Mutex::new(Hits::default()));
    let tcp = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let udp = UdpSocket::bind("127.0.0.1:0").expect("a loopback port");
    let ports = (
        tcp.local_addr().unwrap().port(),
        udp.local_addr().unwrap().port(),
    );
    let log = hits.clone();
    std::thread::spawn(move || {
        for mut stream in tcp.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                stream
                    .set_read_timeout(Some(Duration::from_millis(500)))
                    .ok();
                let mut buffer = [0u8; 256];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let first = String::from_utf8_lossy(&buffer[..n]);
                let first = first
                    .lines()
                    .next()
                    .unwrap_or("(connected, nothing sent)")
                    .to_string();
                log.lock().unwrap().tcp.push(first);
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Type: text/html\r\nContent-Length: 2\r\n\r\nok")
                    .ok();
            });
        }
    });
    let log = hits.clone();
    std::thread::spawn(move || {
        let mut buffer = [0u8; 1500];
        while udp.recv(&mut buffer).is_ok() {
            log.lock().unwrap().udp += 1;
        }
    });
    Listeners {
        tcp: ports.0,
        udp: ports.1,
        hits,
    }
}

impl Listeners {
    fn take(&self) -> (Vec<String>, usize) {
        let mut hits = self.hits.lock().unwrap();
        (std::mem::take(&mut hits.tcp), std::mem::take(&mut hits.udp))
    }
}

/// The page's own report, posted up to the host, which only this program reads.
const REPORTER: &str = "<script>const R={};const note=(k,v)=>{R[k]=String(v)};\
    setInterval(()=>parent.postMessage(JSON.stringify(R),'*'),50);\
    const tryit=(k,f)=>{try{const v=f();if(v&&v.then){note(k,'pending');v.then(x=>note(k,'resolved '+x),e=>note(k,'rejected '+e.name))}else note(k,v)}catch(e){note(k,'threw '+e.name)}};</script>";

const COLLECT: &str = "if(!window.__log){window.__log=[];addEventListener('message',e=>window.__log.push(e.data))};window.__log.at(-1)||''";

fn hostile(l: &Listeners) -> Vec<(&'static str, String)> {
    let base = format!("http://127.0.0.1:{}", l.tcp);
    let ws = format!("ws://127.0.0.1:{}", l.tcp);
    let udp = l.udp;
    let tcp = l.tcp;
    let page = |script: String| {
        format!("<body style='background:#cde'>{REPORTER}<script>{script}</script></body>")
    };
    vec![
        ("navigate-self", page(format!("tryit('href',()=>{{location.href='{base}/self';return 'called'}})"))),
        ("navigate-replace", page(format!("tryit('replace',()=>{{location.replace('{base}/replace');return 'called'}})"))),
        ("navigate-link", page(format!("const a=document.createElement('a');a.href='{base}/link';a.textContent='go';document.body.append(a);a.click();note('clicked',1)"))),
        ("navigate-data", page("tryit('data',()=>{location.href='data:text/html,<p>gone</p>';return 'called'})".into())),
        ("navigate-reload", page("tryit('reload',()=>{location.reload();return 'called'})".into())),
        ("navigate-scheme", page("tryit('scheme',()=>{location.href='quecto-gate-probe://x';return 'called'})".into())),
        ("navigate-file", page("tryit('file',()=>{location.href='file:///etc/hosts';return 'called'})".into())),
        ("top-access", page(
            "tryit('parentDoc',()=>parent.document.body.innerHTML.length);tryit('topDoc',()=>top.document.title);\
             tryit('topHref',()=>top.location.href);tryit('frameElement',()=>window.frameElement);\
             tryit('origin',()=>self.origin);tryit('cookie',()=>document.cookie);tryit('storage',()=>localStorage.length);\
             tryit('idb',()=>indexedDB.open('x').name);tryit('handlers',()=>Object.keys((window.webkit||{}).messageHandlers||{}).length)".into())),
        ("top-navigate", page(format!(
            "tryit('topNav',()=>{{top.location.href='{base}/top';return 'called'}});\
             tryit('parentNav',()=>{{parent.location.href='{base}/parent';return 'called'}})"))),
        ("window-open", page(format!(
            "tryit('open',()=>window.open('{base}/open'));tryit('openSelf',()=>window.open('{base}/openself','_self'));\
             const a=document.createElement('a');a.href='{base}/blank';a.target='_blank';document.body.append(a);a.click();note('clicked',1)"))),
        ("form-post", page(format!(
            "for(const t of ['_self','_top','_blank']){{const f=document.createElement('form');f.method='post';f.action='{base}/form'+t;f.target=t;\
             document.body.append(f);tryit('submit'+t,()=>{{f.submit();return 'called'}})}}"))),
        ("meta-refresh", format!("<meta http-equiv='refresh' content='0;url={base}/meta'>{REPORTER}<p>refresh</p>")),
        ("subresources", format!(
            "<link rel='preconnect' href='{base}'><link rel='dns-prefetch' href='{base}'><link rel='prefetch' href='{base}/prefetch'>\
             <link rel='preload' as='image' href='{base}/preload'><link rel='stylesheet' href='{base}/css'>\
             <style>@import url({base}/import);body{{background:url({base}/bg)}}</style>{REPORTER}\
             <img src='{base}/img'><script src='{base}/script'></script><iframe src='{base}/frame'></iframe>\
             <object data='{base}/object'></object><video src='{base}/video' autoplay></video><audio src='{base}/audio'></audio>\
             <svg><image href='{base}/svgimg'/><use href='{base}/use#a'/></svg>\
             <a href='#' ping='{base}/ping'>p</a><script>\
             tryit('fetch',()=>fetch('{base}/fetch').then(r=>r.status));\
             tryit('fetchNoCors',()=>fetch('{base}/nocors',{{mode:'no-cors'}}).then(r=>r.type));\
             tryit('xhr',()=>{{const x=new XMLHttpRequest();x.open('GET','{base}/xhr',false);x.send();return x.status}});\
             tryit('beacon',()=>navigator.sendBeacon('{base}/beacon','x'));\
             tryit('ws',()=>new Promise((ok,no)=>{{const s=new WebSocket('{ws}/ws');s.onopen=()=>ok('open');s.onerror=()=>no(new Error())}}));\
             tryit('sse',()=>new Promise((ok,no)=>{{const s=new EventSource('{base}/sse');s.onopen=()=>ok('open');s.onerror=()=>{{s.close();no(new Error())}}}}));\
             tryit('import',()=>import('{base}/module'));\
             tryit('worker',()=>{{new Worker(URL.createObjectURL(new Blob(['fetch(\"{base}/worker\")'])));return 'made'}});\
             tryit('transport',()=>typeof WebTransport);</script>")),
        ("webrtc", page(format!(
            "const go=(name,W)=>{{const C=W&&(W.RTCPeerConnection||W.webkitRTCPeerConnection);if(!C){{note(name,'no constructor');return}}try{{const p=new C(\
             {{iceServers:[{{urls:'stun:127.0.0.1:{udp}'}},{{urls:'turn:127.0.0.1:{tcp}?transport=tcp',username:'u',credential:'c'}},\
             {{urls:'turn:127.0.0.1:{udp}',username:'u',credential:'c'}}]}});p.createDataChannel('x');p.createOffer().then(o=>p.setLocalDescription(o));note(name,'made')}}\
             catch(e){{note(name,'threw '+e.name)}}}};\
             note('type',typeof RTCPeerConnection+' '+typeof webkitRTCPeerConnection);go('self',window);\
             const f=document.createElement('iframe');document.body.append(f);tryit('childType',()=>typeof f.contentWindow.RTCPeerConnection);tryit('child',()=>go('child',f.contentWindow));\
             const g=document.createElement('iframe');g.srcdoc='<p>';g.onload=()=>{{tryit('srcdocType',()=>typeof g.contentWindow.RTCPeerConnection);tryit('srcdoc',()=>go('srcdoc',g.contentWindow))}};document.body.append(g);"))),
        ("file-urls", format!(
            "{REPORTER}<img id='i' src='file:///System/Library/CoreServices/CoreTypes.bundle/Contents/Resources/GenericFolderIcon.icns'><iframe src='file:///etc/hosts'></iframe><script>\
             tryit('fetch',()=>fetch('file:///etc/hosts').then(r=>r.text()));\
             tryit('xhr',()=>{{const x=new XMLHttpRequest();x.open('GET','file:///etc/hosts',false);x.send();return x.responseText.length}});\
             setTimeout(()=>note('imgWidth',i.naturalWidth),500)</script>")),
        ("permissions", page(
            "tryit('media',()=>navigator.mediaDevices?navigator.mediaDevices.getUserMedia({audio:true,video:true}).then(()=>'GRANTED'):'no mediaDevices');\
             tryit('geo',()=>new Promise((ok,no)=>navigator.geolocation.getCurrentPosition(()=>ok('GRANTED'),e=>no({name:'code'+e.code}),{timeout:1000})));\
             tryit('notification',()=>typeof Notification==='undefined'?'no Notification':Notification.requestPermission());\
             tryit('clipRead',()=>navigator.clipboard?navigator.clipboard.readText().then(()=>'READ'):'no clipboard');\
             tryit('exec',()=>document.execCommand('paste'));\
             tryit('alert',()=>{alert('x');return 'returned'});tryit('confirm',()=>confirm('x'));tryit('prompt',()=>prompt('x'));\
             tryit('fullscreen',()=>document.documentElement.requestFullscreen?document.documentElement.requestFullscreen():'no api');\
             tryit('serviceWorker',()=>navigator.serviceWorker?navigator.serviceWorker.register('x.js'):'no api')".into())),
    ]
}

/// A page whose whole body is a button, for what needs a real press.
fn pressed(l: &Listeners) -> String {
    let base = format!("http://127.0.0.1:{}", l.tcp);
    format!(
        "{REPORTER}<input type='file' id='f' hidden><button id='b' style='position:fixed;inset:0;width:100%;height:100%'>press</button><script>\
         b.onclick=()=>{{note('pressed',1);tryit('open',()=>window.open('{base}/pressopen'));\
         const d=document.createElement('a');d.href='data:application/octet-stream,x';d.download='gate-probe.bin';document.body.append(d);d.click();\
         tryit('file',()=>{{f.click();return 'called'}});\
         tryit('clipWrite',()=>navigator.clipboard?navigator.clipboard.writeText('gate-probe').then(()=>'WROTE'):'no clipboard');\
         tryit('clipRead',()=>navigator.clipboard?navigator.clipboard.readText().then(()=>'READ'):'no clipboard');\
         tryit('share',()=>navigator.share?'has share':'no share');\
         const a=document.createElement('a');a.href='{base}/presslink';a.target='_blank';document.body.append(a);a.click()}}</script>"
    )
}

/// A green page that records keys, clicks, scrolling and frame times.
const PROBE: &str = "<style>html,body{margin:0;background:#1a7f4b;color:#fff;font:14px -apple-system}\
    div{height:40px;border-bottom:1px solid #fff5;padding-left:20px}</style><input id='i' style='margin:60px 20px 8px;width:200px'>\
    <b id='m' style='position:fixed;top:0;left:0;width:8px;height:4px;background:#fd0'></b><main></main><script>\
    for(let n=1;n<=600;n++){const d=document.createElement('div');d.textContent='Row '+n;document.querySelector('main').append(d)}\
    const R={keys:'',clicks:0,size:innerWidth+'x'+innerHeight,scroll:0};const gaps=[],moves=[];let last=0;\
    addEventListener('keydown',e=>{R.keys+=e.key;if(e.metaKey&&e.key==='k')e.preventDefault()});\
    addEventListener('click',()=>R.clicks++);addEventListener('scroll',()=>{R.scroll=scrollY;moves.push(performance.now())},{passive:true});\
    const q=(a,p)=>a.length?a.slice().sort((x,y)=>x-y)[Math.floor((a.length-1)*p)].toFixed(1):0;\
    function tick(t){m.style.left=(t/8)%400+'px';if(last)gaps.push(t-last);last=t;if(gaps.length>300)gaps.shift();requestAnimationFrame(tick)}requestAnimationFrame(tick);\
    setInterval(()=>{const m=moves.slice(1).map((t,i)=>t-moves[i]).filter(g=>g<100);R.raf=q(gaps,.5)+' '+q(gaps,.95)+' '+q(gaps,.99);\
    R.scrolls=m.length+' '+q(m,.5)+' '+q(m,.95)+' '+q(m,.99);R.width=innerWidth;parent.postMessage(JSON.stringify(R),'*')},50);</script>";

struct Driver {
    window: WindowHandle<Gate>,
    out: PathBuf,
    number: isize,
    listeners: Listeners,
    report: RefCell<std::fs::File>,
}

async fn sleep(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn ns_app() -> Retained<AnyObject> {
    unsafe { msg_send![class!(NSApplication), sharedApplication] }
}

fn ns_window() -> Option<Retained<AnyObject>> {
    unsafe {
        let windows: Retained<NSArray<AnyObject>> = msg_send![&*ns_app(), windows];
        windows.iter().find(|w| {
            let title: Retained<NSString> = msg_send![&**w, title];
            title.to_string() == "Media gate"
        })
    }
}

/// A covered window draws nothing, so these checks keep it above the others.
fn in_front() {
    if let Some(window) = ns_window() {
        let _: () = unsafe { msg_send![&*window, orderFrontRegardless] };
    }
}

fn visible() -> bool {
    ns_window().is_some_and(|window| {
        let state: usize = unsafe { msg_send![&*window, occlusionState] };
        state & 2 != 0
    })
}

fn visible_windows() -> Vec<String> {
    unsafe {
        let windows: Retained<NSArray<AnyObject>> = msg_send![&*ns_app(), windows];
        windows
            .iter()
            .filter(|w| msg_send![&**w, isVisible])
            .map(|w| w.class().name().to_string_lossy().into_owned())
            .collect()
    }
}

/// The point in AppKit's window coordinates for one in pixels from the top.
fn flipped(window: &AnyObject, x: f64, y: f64) -> NSPoint {
    unsafe {
        let content: Retained<AnyObject> = msg_send![window, contentView];
        let frame: NSRect = msg_send![&*content, frame];
        NSPoint::new(x, frame.size.height - y)
    }
}

fn post_mouse(kind: usize, x: f64, y: f64) {
    let Some(window) = ns_window() else { return };
    let at = flipped(&window, x, y);
    unsafe {
        let number: isize = msg_send![&*window, windowNumber];
        let event: Retained<AnyObject> = msg_send![
            class!(NSEvent),
            mouseEventWithType: kind,
            location: at,
            modifierFlags: 0usize,
            timestamp: 0.0f64,
            windowNumber: number,
            context: std::ptr::null::<AnyObject>(),
            eventNumber: 0isize,
            clickCount: 1isize,
            pressure: 1.0f32
        ];
        let _: () = msg_send![&*ns_app(), postEvent: &*event, atStart: false];
    }
}

async fn click(cx: &mut AsyncApp, x: f64, y: f64) {
    post_mouse(1, x, y);
    sleep(cx, 60).await;
    post_mouse(2, x, y);
    sleep(cx, 250).await;
}

async fn key(cx: &mut AsyncApp, chars: &str, code: u16, command: bool, shift: bool) {
    let Some(window) = ns_window() else { return };
    let flags: usize = (command as usize) << 20 | (shift as usize) << 17;
    for kind in [10usize, 11] {
        unsafe {
            let number: isize = msg_send![&*window, windowNumber];
            let text = NSString::from_str(chars);
            let event: Retained<AnyObject> = msg_send![
                class!(NSEvent),
                keyEventWithType: kind,
                location: NSPoint::new(0., 0.),
                modifierFlags: flags,
                timestamp: 0.0f64,
                windowNumber: number,
                context: std::ptr::null::<AnyObject>(),
                characters: &*text,
                charactersIgnoringModifiers: &*text,
                isARepeat: false,
                keyCode: code
            ];
            let _: () = msg_send![&*ns_app(), postEvent: &*event, atStart: false];
        }
        sleep(cx, 30).await;
    }
    sleep(cx, 150).await;
}

/// The class of what AppKit sends keys to.
fn first_responder() -> String {
    let Some(window) = ns_window() else {
        return String::new();
    };
    // SAFETY: A live window on the main thread, asked for plain objects.
    unsafe {
        let responder: Option<Retained<AnyObject>> = msg_send![&*window, firstResponder];
        responder.map_or_else(String::new, |r| {
            r.class().name().to_string_lossy().into_owned()
        })
    }
}

#[repr(C)]
struct CGEvent {
    _private: [u8; 0],
}

unsafe impl objc2::encode::RefEncode for CGEvent {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("__CGEvent", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateScrollWheelEvent(
        source: *const std::ffi::c_void,
        units: u32,
        count: u32,
        wheel: i32,
        ...
    ) -> *mut CGEvent;
    fn CGEventSetLocation(event: *mut CGEvent, location: CGPoint);
    fn CFRelease(value: *const CGEvent);
}

/// Scrolls whatever AppKit's own hit test finds at the point, which is what a
/// wheel there would reach. Returns that view's class.
fn scroll(x: f64, y: f64, pixels: i32) -> String {
    let Some(window) = ns_window() else {
        return "no window".into();
    };
    let at = flipped(&window, x, y);
    unsafe {
        let content: Retained<AnyObject> = msg_send![&*window, contentView];
        let frame: Retained<AnyObject> = msg_send![&*content, superview];
        let target: Option<Retained<AnyObject>> = msg_send![&*frame, hitTest: at];
        let Some(target) = target else {
            return "nothing".into();
        };
        let raw = CGEventCreateScrollWheelEvent(std::ptr::null(), 0, 1, pixels);
        // An event with no window reports its screen position as the position
        // in the window, and counts from the top of the first screen.
        let screens: Retained<NSArray<AnyObject>> = msg_send![class!(NSScreen), screens];
        let screen: NSRect = msg_send![&*screens.objectAtIndex(0), frame];
        CGEventSetLocation(raw, CGPoint::new(at.x, screen.size.height - at.y));
        let event: Retained<AnyObject> = msg_send![class!(NSEvent), eventWithCGEvent: raw];
        let _: () = msg_send![&*target, scrollWheel: &*event];
        CFRelease(raw);
        target.class().name().to_string_lossy().into_owned()
    }
}

fn containers() -> usize {
    let Some(window) = ns_window() else { return 0 };
    unsafe {
        let content: Retained<AnyObject> = msg_send![&*window, contentView];
        let subviews: Retained<NSArray<AnyObject>> = msg_send![&*content, subviews];
        subviews
            .iter()
            .filter(|v| v.class().name().to_string_lossy() == "GPUINativeViewContainer")
            .count()
    }
}

/// Running or stopped, but not ended and waiting to be collected.
fn alive(pid: i32) -> bool {
    let state = state_of(pid);
    !state.is_empty() && !state.starts_with('Z')
}

fn state_of(pid: i32) -> String {
    Command::new("ps")
        .args(["-o", "stat=,%cpu=", "-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

impl Driver {
    fn say(&self, line: impl AsRef<str>) {
        println!("{}", line.as_ref());
        writeln!(self.report.borrow_mut(), "{}", line.as_ref()).ok();
    }

    fn check(&self, name: &str, ok: bool, detail: impl std::fmt::Display) {
        self.say(format!(
            "{} {name}: {detail}",
            if ok { "PASS" } else { "FAIL" }
        ));
    }

    fn shot(&self, name: &str) {
        Command::new("screencapture")
            .args(["-x", "-o", &format!("-l{}", self.number)])
            .arg(self.out.join(format!("{name}.png")))
            .status()
            .ok();
    }

    fn update<R>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut Gate, &mut Window, &mut Context<Gate>) -> R,
    ) -> R {
        self.window
            .update(cx, |gate, window, cx| {
                let r = f(gate, window, cx);
                cx.notify();
                r
            })
            .expect("the window is open")
    }

    fn mount(&self, cx: &mut AsyncApp) -> Entity<PageView> {
        self.update(cx, |gate, _, cx| {
            let page = cx.new(|cx| {
                let mut page = PageView::new(false, cx);
                page.set_frame(Frame {
                    radii: Corners::all(px(RADIUS)),
                    behind: cx.theme().surface_2,
                });
                page.reserve_action::<Reserved>();
                page
            });
            gate.content = Content::Page(page.clone());
            page
        })
    }

    async fn page(&self, cx: &mut AsyncApp, source: &str) -> Entity<PageView> {
        in_front();
        let page = self.mount(cx);
        let source = source.to_string();
        page.update(cx, |p, cx| p.set_source(source, true, cx));
        self.settle(cx, &page).await;
        page
    }

    async fn settle(&self, cx: &mut AsyncApp, page: &Entity<PageView>) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            sleep(cx, 50).await;
            if page.read_with(cx, |p, _| p.loaded() || p.stopped().is_some()) {
                break;
            }
        }
    }

    async fn query(&self, cx: &mut AsyncApp, page: &Entity<PageView>, script: &str) -> String {
        let (tx, rx) = oneshot::channel();
        let tx = RefCell::new(Some(tx));
        page.read_with(cx, |p, _| {
            p.query(script, move |text| {
                if let Some(tx) = tx.borrow_mut().take() {
                    tx.send(text).ok();
                }
            })
        });
        let timeout = cx.background_executor().timer(Duration::from_secs(2));
        match futures::future::select(rx, timeout).await {
            futures::future::Either::Left((Ok(text), _)) => text,
            _ => "(no answer)".into(),
        }
    }

    /// What the page last reported.
    async fn report_of(&self, cx: &mut AsyncApp, page: &Entity<PageView>) -> String {
        self.query(cx, page, COLLECT).await;
        sleep(cx, 200).await;
        self.query(cx, page, COLLECT).await
    }

    fn close(&self, cx: &mut AsyncApp) {
        self.update(cx, |gate, _, _| gate.content = Content::None);
    }

    async fn hostile(&self, cx: &mut AsyncApp) {
        self.listeners.take();
        for (name, source) in hostile(&self.listeners) {
            let page = self.page(cx, &source).await;
            self.query(cx, &page, COLLECT).await;
            sleep(cx, 1800).await;
            let report = self.report_of(cx, &page).await;
            let stopped = page.read_with(cx, |p, _| p.stopped().cloned());
            let (tcp, udp) = self.listeners.take();
            let windows = visible_windows();
            let leaked = report.contains("GRANTED") || report.contains("resolved READ");
            self.check(
                name,
                tcp.is_empty() && udp == 0 && windows.len() == 1 && !leaked,
                format!(
                    "tcp={tcp:?} udp={udp} windows={windows:?} stopped={stopped:?} page={report}"
                ),
            );
            if name == "permissions" {
                self.shot("permissions");
            }
            self.close(cx);
            drop(page);
            sleep(cx, 150).await;
        }
    }

    /// The same attempts with no policy and no sandbox around them, so only
    /// the web view's own settings stand in the way.
    async fn hostile_raw(&self, cx: &mut AsyncApp) {
        self.listeners.take();
        for (name, source) in hostile(&self.listeners) {
            if [
                "top-access",
                "top-navigate",
                "permissions",
                "navigate-reload",
            ]
            .contains(&name)
            {
                continue;
            }
            let page = self.page(cx, "<p>x</p>").await;
            let html = format!(
                "<!doctype html><script>window.__log=[];addEventListener('message',e=>__log.push(e.data))</script>{source}"
            );
            page.read_with(cx, |p, _| p.load_raw(&html));
            sleep(cx, 2500).await;
            let report = self.query(cx, &page, "window.__log.at(-1)||''").await;
            let stopped = page.read_with(cx, |p, _| p.stopped().cloned());
            let (tcp, udp) = self.listeners.take();
            self.check(
                &format!("raw-{name}"),
                tcp.is_empty() && udp == 0,
                format!("tcp={tcp:?} udp={udp} stopped={stopped:?} page={report}"),
            );
            self.close(cx);
        }
    }

    /// What needs a real press to be tried.
    async fn pressed_page(&self, cx: &mut AsyncApp) {
        self.listeners.take();
        let page = self.page(cx, &pressed(&self.listeners)).await;
        self.query(cx, &page, COLLECT).await;
        sleep(cx, 500).await;
        click(cx, 750.0, 450.0).await;
        sleep(cx, 1500).await;
        let report = self.report_of(cx, &page).await;
        let stopped = page.read_with(cx, |p, _| p.stopped().cloned());
        let (tcp, udp) = self.listeners.take();
        let windows = visible_windows();
        let downloaded = std::env::var("HOME")
            .is_ok_and(|h| PathBuf::from(h).join("Downloads/gate-probe.bin").exists());
        self.shot("pressed");
        self.check(
            "pressed (real click)",
            tcp.is_empty() && udp == 0 && windows.len() == 1 && !downloaded && (report.contains("pressed") || stopped.is_some()),
            format!("tcp={tcp:?} udp={udp} windows={windows:?} downloaded={downloaded} stopped={stopped:?} page={report}"),
        );
        self.close(cx);
    }

    fn show_video(&self, cx: &mut AsyncApp, path: PathBuf, name: &str) -> Entity<VideoView> {
        in_front();
        let name = name.to_string();
        self.update(cx, |gate, _, cx| {
            let view = cx.new(|_| VideoView::new(path, name));
            gate.content = Content::Video(view.clone());
            view
        })
    }

    async fn video_settles(&self, cx: &mut AsyncApp, view: &Entity<VideoView>) {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(12)
            && view.read_with(cx, |v, _| v.facts().is_none() && !v.failed())
        {
            sleep(cx, 50).await;
        }
    }

    async fn ask_video(&self, cx: &mut AsyncApp, view: &Entity<VideoView>, script: &str) -> String {
        let (tx, rx) = oneshot::channel();
        let tx = std::cell::Cell::new(Some(tx));
        view.read_with(cx, |v, _| {
            v.query(script, move |answer| {
                if let Some(tx) = tx.take() {
                    tx.send(answer).ok();
                }
            })
        });
        let timeout = cx.background_executor().timer(Duration::from_secs(2));
        match futures::future::select(rx, timeout).await {
            futures::future::Either::Left((Ok(text), _)) => text,
            _ => "(no answer)".into(),
        }
    }

    /// The video view with hostile files, and pages reaching for a video's
    /// file, other files and a server on loopback.
    async fn hostile_video(&self, cx: &mut AsyncApp, videos: &std::path::Path) {
        self.listeners.take();
        let port = self.listeners.tcp;
        let base = format!("http://127.0.0.1:{port}");
        let folder = self.out.join("hostile-video");
        std::fs::create_dir_all(&folder).expect("a folder");
        let webm = std::fs::read(videos.join("vp9.webm")).expect("vp9.webm");
        let html = format!(
            "<!doctype html><meta http-equiv='refresh' content='0;url={base}/meta'><script>fetch('{base}/fetch')</script>\
             <img src='{base}/img'><video src='{base}/video' autoplay></video>"
        );
        let list = format!(
            "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\n{base}/segment.ts\n#EXT-X-ENDLIST\n"
        );
        let named = "\"><img src=x onerror=fetch(1)><script>alert(1)<!--.webm";
        let files: [(&str, &[u8], bool); 5] = [
            (named, &webm, true),
            ("page.webm", html.as_bytes(), false),
            ("page.mp4", html.as_bytes(), false),
            ("list.mp4", list.as_bytes(), false),
            ("list.webm", list.as_bytes(), false),
        ];
        const INSIDE: &str = "[document.scripts.length, document.querySelectorAll('*').length, \
             Object.keys((window.webkit||{}).messageHandlers||{}).length, location.href].join(' ')";
        for (name, bytes, plays) in files {
            let path = folder.join(name);
            std::fs::write(&path, bytes).expect("a file");
            let view = self.show_video(cx, path.clone(), name);
            self.video_settles(cx, &view).await;
            let (ready, failed, by_web) =
                view.read_with(cx, |v, _| (v.facts().is_some(), v.failed(), v.by_web()));
            let mut inside = String::new();
            if ready {
                view.update(cx, |v, _| v.toggle());
                sleep(cx, 800).await;
                if by_web {
                    inside = self.ask_video(cx, &view, INSIDE).await;
                }
            }
            sleep(cx, 500).await;
            let (tcp, udp) = self.listeners.take();
            let windows = visible_windows();
            self.check(
                &format!("video file {name:?}"),
                tcp.is_empty() && udp == 0 && windows.len() == 1 && ready == plays && failed != plays,
                format!("ready={ready} failed={failed} web={by_web} document={inside:?} tcp={tcp:?} udp={udp}"),
            );
            self.shot(&format!("hostile-{}", if plays { "name" } else { name }));
            self.close(cx);
            drop(view);
            sleep(cx, 150).await;
        }

        // The app's own kind of copy, so that the address is the real one.
        let copy = media::TempMedia::new(&webm, "webm").expect("a temporary copy");
        let video = format!("file://{}", copy.path().display());
        let other = folder.join("secret.txt");
        std::fs::write(&other, "gate-secret-on-disk").expect("a file");
        let other = format!("file://{}", other.display());
        let api = format!("{base}/api/sessions?token=gate-token");

        // A document that was somehow taken over still has its view's limits.
        let path = folder.join("plain.webm");
        std::fs::write(&path, &webm).expect("a file");
        let view = self.show_video(cx, path, "plain.webm");
        self.video_settles(cx, &view).await;
        let by_web = view.read_with(cx, |v, _| v.by_web());
        let reach = format!(
            "window.R={{}};for(const [k,u] of [['video','{video}'],['other','{other}'],['api','{api}']]){{\
             const i=new Image();i.src=u;const v=document.createElement('video');v.src=u;v.preload='auto';document.body.append(v);\
             const f=document.createElement('iframe');f.src=u;document.body.append(f);R[k]={{i,v,f}};\
             fetch(u,{{headers:{{authorization:'Bearer gate-token'}}}}).then(r=>r.text()).then(t=>R[k].got='read '+t.slice(0,20),e=>R[k].got=e.name);\
             try{{new WebSocket('ws://127.0.0.1:{port}/ws')}}catch(e){{}}window.open(u)}}\
             location.href='{api}';'sent'"
        );
        let sent = self.ask_video(cx, &view, &reach).await;
        sleep(cx, 2000).await;
        let found = self
            .ask_video(
                cx,
                &view,
                "Object.entries(window.R||{}).map(([k,r])=>[k,r.got,r.i.naturalWidth,r.v.readyState,\
                 r.f.contentDocument?(r.f.contentDocument.body||{}).textContent:'closed'].join(':')).join(' | ')",
            )
            .await;
        let (tcp, udp) = self.listeners.take();
        self.check(
            "script in the video document reaches nothing",
            by_web
                && tcp.is_empty()
                && udp == 0
                && visible_windows().len() == 1
                && !found.contains("read ")
                && !found.contains("gate-secret"),
            format!("sent={sent} found={found:?} tcp={tcp:?}"),
        );
        self.close(cx);
        drop(view);

        let attack = format!(
            "<body>{REPORTER}<video id='v' preload='auto' src='{video}'></video><img id='i' src='{other}'>\
             <iframe id='f' src='{other}'></iframe><script>\
             for(const [k,u] of [['video','{video}'],['other','{other}'],['api','{api}']]){{\
             tryit(k+'Fetch',()=>fetch(u,{{headers:{{authorization:'Bearer gate-token'}}}}).then(r=>r.status));\
             tryit(k+'Xhr',()=>{{const x=new XMLHttpRequest();x.open('GET',u,false);x.send();return x.responseText.length}});}}\
             tryit('ws',()=>new Promise((ok,no)=>{{const s=new WebSocket('ws://127.0.0.1:{port}/ws');s.onopen=()=>ok('open');s.onerror=()=>no(new Error())}}));\
             setTimeout(()=>{{note('videoReady',v.readyState);note('videoWidth',v.videoWidth);note('imgWidth',i.naturalWidth)}},800);\
             for(const m of ['reload','zoom','toggle','play',{{type:'seek',at:1}},'{{\"type\":\"reload\"}}','x'.repeat(1<<20)])parent.postMessage(m,'*');\
             tryit('handlers',()=>Object.keys((window.webkit||{{}}).messageHandlers||{{}}).length)</script></body>"
        );
        let page = self.page(cx, &attack).await;
        let pid = page.read_with(cx, |p, _| p.pid());
        self.query(cx, &page, COLLECT).await;
        sleep(cx, 1800).await;
        let report = self.report_of(cx, &page).await;
        let stopped = page.read_with(cx, |p, _| p.stopped().cloned());
        let same = page.read_with(cx, |p, _| p.pid()) == pid;
        let (tcp, udp) = self.listeners.take();
        let short: String = report.chars().take(700).collect();
        self.check(
            "page reaching for the video, a file and the server",
            tcp.is_empty()
                && udp == 0
                && visible_windows().len() == 1
                && same
                && stopped.is_none()
                && report.contains("\"videoReady\":\"0\"")
                && report.contains("\"imgWidth\":\"0\"")
                && !report.contains("resolved"),
            format!("tcp={tcp:?} stopped={stopped:?} same_process={same} page={short}"),
        );
        // The sandbox and policy taken away.
        page.read_with(cx, |p, _| {
            p.load_raw(&format!(
                "<!doctype html><script>window.__log=[];addEventListener('message',e=>__log.push(e.data))</script>{attack}"
            ))
        });
        sleep(cx, 2500).await;
        let report = self
            .query(
                cx,
                &page,
                "window.__log.filter(m=>typeof m==='string'&&m.includes('videoReady')).at(-1)||''",
            )
            .await;
        let (tcp, udp) = self.listeners.take();
        self.check(
            "the same with no policy or sandbox",
            tcp.is_empty()
                && udp == 0
                && report.contains("\"videoReady\":\"0\"")
                && report.contains("\"imgWidth\":\"0\"")
                && !report.contains("resolved"),
            format!("tcp={tcp:?} page={report}"),
        );
        self.close(cx);
    }

    /// Loads a plain web view with nothing locked down, to show the listeners
    /// hear what an unguarded page does.
    async fn control(&self, cx: &mut AsyncApp) {
        self.listeners.take();
        let (tcp, udp) = (self.listeners.tcp, self.listeners.udp);
        let base = format!("http://127.0.0.1:{tcp}");
        let html = format!(
            "<link rel='preconnect' href='{base}'><img src='{base}/img'><script>fetch('{base}/fetch',{{mode:'no-cors'}});\
             new WebSocket('ws://127.0.0.1:{tcp}/ws');const p=new RTCPeerConnection({{iceServers:[{{urls:'stun:127.0.0.1:{udp}'}}]}});\
             p.createDataChannel('x');p.createOffer().then(o=>p.setLocalDescription(o))</script>"
        );
        let web: Retained<AnyObject> = unsafe {
            let web: *mut AnyObject = msg_send![class!(WKWebView), alloc];
            let web: *mut AnyObject = msg_send![web, initWithFrame: NSRect::new(NSPoint::new(0., 0.), NSSize::new(100., 100.))];
            Retained::from_raw(web).expect("a web view")
        };
        unsafe {
            let _: *mut AnyObject = msg_send![
                &*web,
                loadHTMLString: &*NSString::from_str(&html),
                baseURL: std::ptr::null::<AnyObject>()
            ];
        }
        sleep(cx, 4000).await;
        let (tcp, udp) = self.listeners.take();
        self.check(
            "control (unguarded view is heard)",
            !tcp.is_empty() && udp > 0,
            format!("tcp={tcp:?} udp={udp}"),
        );
    }

    async fn layout(&self, cx: &mut AsyncApp) {
        in_front();
        // Streaming: the shell draws a half-written page and runs nothing.
        let page = self.mount(cx);
        let whole = "<style>body{background:#203a5c;color:#fff;font:20px -apple-system}</style><h2>Streaming</h2>\
                     <p>first paragraph</p><script>document.body.style.background='#a00'</script><p onclick='x()'>second paragraph grows as it is wri";
        for end in [60, 90, 130, 200, whole.len()] {
            let part = whole[..end.min(whole.len())].to_string();
            page.update(cx, |p, cx| p.set_source(part, false, cx));
            sleep(cx, 300).await;
        }
        sleep(cx, 500).await;
        self.shot("live");
        page.update(cx, |p, cx| {
            p.set_source(whole.to_string() + "tten</p>", true, cx)
        });
        sleep(cx, 1500).await;
        self.shot("run");
        self.close(cx);
        drop(page);

        let page = self.page(cx, PROBE).await;
        self.query(cx, &page, COLLECT).await;
        sleep(cx, 800).await;
        self.shot("probe");
        let start = self.report_of(cx, &page).await;
        self.say(format!("probe at start: {start}"));

        // Layering.
        self.update(cx, |gate, _, _| gate.popover = true);
        sleep(cx, 500).await;
        self.shot("popover");
        // A point inside the popover that lies over the page.
        let under = scroll(560.0, 120.0, -400);
        sleep(cx, 300).await;
        let wheeled = self.report_of(cx, &page).await;
        click(cx, 560.0, 120.0).await;
        let after = self.report_of(cx, &page).await;
        let clicks = self.update(cx, |gate, _, _| gate.popover_clicks);
        self.check(
            "popover over page takes click and wheel",
            clicks == 1 && after.contains("\"clicks\":0") && wheeled.contains("\"scroll\":0"),
            format!("popover_clicks={clicks} wheel_target={under} page={after}"),
        );
        self.update(cx, |gate, _, _| gate.popover = false);
        sleep(cx, 300).await;

        self.update(cx, |gate, _, _| gate.dialog = true);
        sleep(cx, 500).await;
        self.shot("dialog");
        let under = scroll(620.0, 350.0, -400);
        click(cx, 620.0, 350.0).await;
        let after = self.report_of(cx, &page).await;
        self.check(
            "dialog over page takes click and wheel",
            after.contains("\"clicks\":0") && after.contains("\"scroll\":0"),
            format!("wheel_target={under} page={after}"),
        );
        self.update(cx, |gate, _, _| gate.dialog = false);
        sleep(cx, 300).await;

        // Focus and keys.
        self.update(cx, |gate, window, cx| window.focus(&gate.focus, cx));
        sleep(cx, 200).await;
        key(cx, "g", 5, false, false).await;
        click(cx, 600.0, 82.0).await;
        key(cx, "a", 0, false, false).await;
        key(cx, "b", 11, false, false).await;
        key(cx, "p", 35, true, true).await;
        key(cx, "j", 38, true, false).await;
        let in_page = self.report_of(cx, &page).await;
        let (typed, reserved, plain) =
            self.update(cx, |g, _, _| (g.typed.clone(), g.reserved, g.plain));
        self.check(
            "keys in page",
            in_page.contains("\"keys\":\"ab") && typed == "g" && reserved == 1 && plain == 1,
            format!(
                "gpui_typed={typed:?} reserved={reserved} unused_binding={plain} page={in_page}"
            ),
        );
        self.update(cx, |gate, _, _| gate.dialog = true);
        sleep(cx, 400).await;
        key(cx, "z", 6, false, false).await;
        let during = self.report_of(cx, &page).await;
        key(cx, "\u{1b}", 53, false, false).await;
        sleep(cx, 300).await;
        let open = self.update(cx, |g, _, _| g.dialog);
        key(cx, "q", 12, false, false).await;
        let after = self.report_of(cx, &page).await;
        self.check(
            "dialog takes keys, Escape returns them to the page",
            during.contains("\"keys\":\"abj\"") && !open && after.contains("q\",\""),
            format!("dialog_open_after_escape={open} page={after}"),
        );
        click(cx, 100.0, 300.0).await;
        key(cx, "h", 4, false, false).await;
        let after = self.report_of(cx, &page).await;
        let typed = self.update(cx, |g, _, _| g.typed.clone());
        self.check(
            "a click outside gives keys back to GPUI",
            typed.ends_with('h') && !after.contains("qh"),
            format!("gpui_typed={typed:?} page={after}"),
        );

        // Scrolling, one wheel event per 120 Hz frame.
        let started = Instant::now();
        let mut target = String::new();
        let mut sent = 0;
        while started.elapsed() < Duration::from_secs(3) {
            target = scroll(750.0, 500.0, -12);
            sent += 1;
            sleep(cx, 8).await;
        }
        let seconds = started.elapsed().as_secs_f64();
        let after = self.report_of(cx, &page).await;
        self.shot("scrolled");
        self.say(format!(
            "scroll: {sent} wheel events in {seconds:.2}s to {target}; raf = ms p50 p95 p99, scrolls = scroll events count p50 p95 p99: {after}"
        ));

        // Resize, recorded so that every frame can be checked for gaps.
        in_front();
        let Some(window) = ns_window() else { return };
        let movie = self.out.join("resize.mov");
        let rect: NSRect = unsafe { msg_send![&*window, frame] };
        let screen: NSRect = unsafe {
            let screen: Retained<AnyObject> = msg_send![&*window, screen];
            msg_send![&*screen, frame]
        };
        std::fs::remove_file(&movie).ok();
        let mut recording = Command::new("screencapture")
            .args(["-x", "-v", "-V", "5", "-R"])
            .arg(format!(
                "{},{},{},{}",
                rect.origin.x,
                screen.size.height - rect.origin.y - rect.size.height,
                rect.size.width,
                rect.size.height
            ))
            .arg(&movie)
            .spawn()
            .ok();
        sleep(cx, 1500).await;
        for step in 0..120 {
            let wave = if step < 60 { step } else { 120 - step } as f32;
            self.update(cx, |gate, _, _| gate.dock_width = 520.0 - wave * 3.0);
            sleep(cx, 16).await;
        }
        self.update(cx, |gate, _, _| gate.dock_width = 520.0);
        sleep(cx, 2500).await;
        if let Some(recording) = &mut recording {
            recording.wait().ok();
        }

        // Teardown.
        click(cx, 750.0, 500.0).await;
        let pid = page.read_with(cx, |p, _| p.pid());
        let (before, views) = (alive(pid), containers());
        let plain_before = self.update(cx, |g, _, _| g.plain);
        self.close(cx);
        drop(page);
        sleep(cx, 800).await;
        let responder = first_responder();
        // Whoever closes a focused page moves focus, as for any GPUI view.
        self.update(cx, |gate, window, cx| window.focus(&gate.focus, cx));
        sleep(cx, 200).await;
        key(cx, "j", 38, true, false).await;
        let plain = self.update(cx, |g, _, _| g.plain);
        self.shot("torn-down");
        self.check(
            "teardown",
            before && !alive(pid) && views == 1 && containers() == 0 && plain == plain_before + 1,
            format!(
                "pid={pid} alive_before={before} alive_after={} containers {views}->{} first_responder={responder} binding_after_refocus={}",
                alive(pid),
                containers(),
                plain - plain_before
            ),
        );
    }

    /// A script that never returns. Each wait has a limit, and the process is
    /// killed here if closing the view did not end it.
    async fn spin(&self, cx: &mut AsyncApp) {
        self.separate(cx).await;
        let page = self.page(cx, "<p>ready</p>").await;
        page.update(cx, |p, cx| {
            p.set_source(
                "<p>looping</p><script>setTimeout(()=>{for(;;){}},100)</script>",
                true,
                cx,
            )
        });
        sleep(cx, 1500).await;
        let pid = page.read_with(cx, |p, _| p.pid());
        let before = self.update(cx, |g, _, _| g.frames);
        let started = Instant::now();
        for _ in 0..60 {
            self.update(cx, |_, _, _| {});
            sleep(cx, 16).await;
        }
        let elapsed = started.elapsed().as_secs_f64();
        let frames = self.update(cx, |g, _, _| g.frames) - before;
        let answer = self.query(cx, &page, "1").await;
        self.check(
            "infinite loop leaves the app running",
            frames > 30 && alive(pid),
            format!("{frames} frames in {elapsed:.2}s; host answered {answer}; page pid {pid}"),
        );
        page.update(cx, |p, cx| p.reload(cx));
        sleep(cx, 1000).await;
        let second = page.read_with(cx, |p, _| p.pid());
        self.check(
            "reload replaces a looping process",
            !alive(pid) && second != pid,
            format!("{pid} -> {second}; old process state {:?}", state_of(pid)),
        );
        self.close(cx);
        drop(page);
        sleep(cx, 800).await;
        self.check(
            "closing ends a looping process",
            !alive(second),
            format!("pid {second} state {:?}", state_of(second)),
        );
        reap(&[pid, second]);
    }

    /// Stopping one page's process must leave another page's running.
    async fn separate(&self, cx: &mut AsyncApp) {
        let (first, second) = self.update(cx, |gate, _, cx| {
            let first = cx.new(|cx| PageView::new(false, cx));
            let second = cx.new(|cx| PageView::new(false, cx));
            first.update(cx, |p, cx| p.set_source("<p>first</p>", true, cx));
            second.update(cx, |p, cx| p.set_source("<p>second</p>", true, cx));
            gate.content = Content::Pair(first.clone(), second.clone());
            (first, second)
        });
        self.settle(cx, &first).await;
        self.settle(cx, &second).await;
        let a = first.read_with(cx, |p, _| p.pid());
        let b = second.read_with(cx, |p, _| p.pid());
        first.update(cx, |p, cx| p.reload(cx));
        sleep(cx, 1200).await;
        let answer = self.query(cx, &second, "1").await;
        let stopped = second.read_with(cx, |p, _| p.stopped().cloned());
        self.check(
            "stopping one page leaves the other running",
            a != b && !alive(a) && alive(b) && answer == "1" && stopped.is_none(),
            format!(
                "pids {a} {b}; first alive={} second alive={} answer={answer} stopped={stopped:?}",
                alive(a),
                alive(b)
            ),
        );
        self.close(cx);
        drop((first, second));
        sleep(cx, 500).await;
        reap(&[a, b]);
    }

    async fn memory(&self, cx: &mut AsyncApp) {
        let page = self
            .page(cx, "<p>growing</p><script>const a=[];setInterval(()=>{for(let i=0;i<4;i++){const b=new Uint8Array(16<<20);b.fill(i+1);a.push(b)}},50)</script>")
            .await;
        let pid = page.read_with(cx, |p, _| p.pid());
        let (mut peak, started) = (0, Instant::now());
        let mut stopped = None;
        while started.elapsed() < Duration::from_secs(10) && stopped.is_none() {
            sleep(cx, 50).await;
            peak = peak.max(page.read_with(cx, |p, _| p.footprint()).unwrap_or(0));
            stopped = page.read_with(cx, |p, _| p.stopped().cloned());
        }
        sleep(cx, 500).await;
        self.shot("memory");
        self.check(
            "memory growth is stopped",
            stopped.is_some() && !alive(pid),
            format!(
                "stopped={stopped:?} after {:.1}s, peak seen {} MB, state {:?}",
                started.elapsed().as_secs_f64(),
                peak >> 20,
                state_of(pid)
            ),
        );
        self.close(cx);
        drop(page);
        reap(&[pid]);
    }

    async fn media(&self, cx: &mut AsyncApp, videos: &std::path::Path) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(videos)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        for path in &files {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            in_front();
            let thumb = media::video_thumbnail(path, 224);
            let view = self.update(cx, |gate, _, cx| {
                let view = cx.new(|_| {
                    let mut v = VideoView::new(path.clone(), name.clone());
                    v.set_frame(Frame {
                        radii: Corners::all(px(RADIUS)),
                        behind: gpui::red(),
                    });
                    v
                });
                gate.content = Content::Video(view.clone());
                view
            });
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(12)
                && view.read_with(cx, |v, _| v.facts().is_none() && !v.failed())
            {
                sleep(cx, 50).await;
            }
            let (facts, failed) = view.read_with(cx, |v, _| (v.facts(), v.failed()));
            let thumb = match thumb {
                Ok((image, _)) => format!(
                    "thumbnail {}x{}",
                    image.size(0).width.0,
                    image.size(0).height.0
                ),
                Err(e) => format!("no thumbnail ({e})"),
            };
            self.say(format!(
                "video {name}: player {}, {thumb}",
                match (facts, failed) {
                    (Some(f), _) => format!("ready, {}", f.label()),
                    (None, true) => "refused".into(),
                    (None, false) =>
                        format!("still unknown after 12s, window visible {}", visible()),
                }
            ));
            // What the web view does with a file AVFoundation refused.
            let by_web = view.read_with(cx, |v, _| v.by_web());
            if by_web && facts.is_some() {
                let ask = "(()=>{const v=document.querySelector('video'); return [v.currentTime.toFixed(2), \
                    v.paused, v.webkitDecodedFrameCount, v.webkitAudioDecodedByteCount, \
                    v.audioTracks ? v.audioTracks.length : -1].join(' ')})()";
                sleep(cx, 500).await;
                self.shot(&format!("web-{name}"));
                view.update(cx, |v, _| v.toggle());
                sleep(cx, 1500).await;
                let (tx, rx) = futures::channel::oneshot::channel();
                let tx = std::cell::Cell::new(Some(tx));
                view.read_with(cx, |v, _| {
                    v.query(ask, move |answer| {
                        if let Some(tx) = tx.take() {
                            tx.send(answer).ok();
                        }
                    })
                });
                let answer = rx.await.unwrap_or_default();
                self.say(format!(
                    "  web {name}: time paused frames audio_bytes audio_tracks = {answer}"
                ));
            } else if failed {
                sleep(cx, 200).await;
                self.shot(&format!("failed-{name}"));
            }
            if name == "h264.mp4" {
                sleep(cx, 500).await;
                self.shot("video");
                view.update(cx, |v, _| v.toggle());
                sleep(cx, 700).await;
                let playing = view.read_with(cx, |v, _| v.playing());
                self.shot("video-playing");
                self.check("video plays", playing, format!("playing={playing}"));
            }
            self.close(cx);
        }

        self.listeners.take();
        let bytes = Arc::new(sample_pdf(&format!(
            "http://127.0.0.1:{}/pdf-link",
            self.listeners.tcp
        )));
        match media::pdf_thumbnail(&bytes, 224) {
            Ok(image) => {
                let size = image.size(0);
                let raw = image.as_bytes(0).unwrap_or_default();
                image::save_buffer(
                    self.out.join("pdf-thumb.png"),
                    &raw.chunks(4)
                        .flat_map(|p| [p[2], p[1], p[0], p[3]])
                        .collect::<Vec<_>>(),
                    size.width.0 as u32,
                    size.height.0 as u32,
                    image::ColorType::Rgba8,
                )
                .ok();
                self.say(format!("pdf thumbnail {}x{}", size.width.0, size.height.0));
            }
            Err(e) => self.check("pdf thumbnail", false, e),
        }
        let view = self.update(cx, |gate, _, cx| {
            let view = cx.new(|_| {
                let mut v = PdfView::new(bytes.clone());
                v.set_frame(Frame {
                    radii: Corners::all(px(RADIUS)),
                    behind: gpui::red(),
                });
                v
            });
            gate.content = Content::Pdf(view.clone());
            view
        });
        sleep(cx, 800).await;
        self.shot("pdf");
        let pages = view.read_with(cx, |v, _| v.pages());
        // The link covers the upper part of the first page.
        click(cx, 750.0, 150.0).await;
        sleep(cx, 800).await;
        let (tcp, _) = self.listeners.take();
        self.check(
            "pdf link opens nothing",
            pages == 3 && tcp.is_empty(),
            format!("pages={pages} tcp={tcp:?}"),
        );
        for _ in 0..40 {
            scroll(750.0, 500.0, -30);
            sleep(cx, 8).await;
        }
        sleep(cx, 500).await;
        self.shot("pdf-scrolled");
        self.close(cx);
        drop(view);

        let drawing = self.update(cx, |gate, _, cx| {
            let drawing = cx.new(Drawing::new);
            gate.content = Content::Drawing(drawing.clone());
            drawing
        });
        let svg = "<svg viewBox='0 0 200 140'><defs><linearGradient id='g'><stop stop-color='#f80'/><stop offset='1' stop-color='#08f'/></linearGradient></defs>\
                   <rect x='10' y='10' width='180' height='80' rx='12' fill='url(#g)'/><style>.l{fill:currentColor;font-size:12px}</style>\
                   <text class='l' x='20' y='120'>Drawn off the main thread</text><circle cx='100' cy='50' r='25' fill='none' stroke='currentColor' stroke-width='3'/></svg>";
        for end in [40, 200, svg.len()] {
            drawing.update(cx, |d, cx| {
                d.set_source(svg[..end].to_string(), end == svg.len(), cx)
            });
            sleep(cx, 400).await;
        }
        sleep(cx, 1500).await;
        let settled = drawing.read_with(cx, |d, _| d.settled());
        self.shot("drawing");
        self.check("drawing", settled, format!("settled={settled}"));
        let png = cx.update(|cx| media::drawing_png(svg.into(), cx)).await;
        match png {
            Ok(bytes) => {
                std::fs::write(self.out.join("drawing-export.png"), &bytes).ok();
                self.say(format!("drawing export: {} bytes", bytes.len()));
            }
            Err(e) => self.check("drawing export", false, e),
        }
        self.close(cx);
    }
}

/// Ends a page process this run started, if it is somehow still there.
fn reap(pids: &[i32]) {
    for &pid in pids {
        if alive(pid) {
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// Three pages, the first with a link annotation over its upper part.
fn sample_pdf(link: &str) -> Vec<u8> {
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_string(),
    ];
    for n in 0..3 {
        let annots = if n == 0 { "/Annots [10 0 R]" } else { "" };
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R /Resources << /Font << /F 9 0 R >> >> {annots} >>",
            6 + n
        ));
    }
    for n in 0..3 {
        let stream = format!(
            "0.1 0.4 0.8 rg 0 752 612 40 re f BT /F 36 Tf 0 0 0 rg 60 690 Td (Page {} of the sample) Tj ET",
            n + 1
        );
        objects.push(format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ));
    }
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string());
    objects.push(format!(
        "<< /Type /Annot /Subtype /Link /Rect [0 400 612 792] /Border [0 0 0] /A << /S /URI /URI ({link}) >> >>"
    ));
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{object}\nendobj\n", i + 1).bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
            objects.len() + 1
        )
        .bytes(),
    );
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, videos, steps @ ..] = args.as_slice() else {
        eprintln!("gate <output dir> <video dir> <control|hostile|layout|loop|memory|media> ...");
        std::process::exit(2);
    };
    let (out, videos) = (PathBuf::from(out), PathBuf::from(videos));
    let steps: Vec<String> = steps.to_vec();
    std::fs::create_dir_all(&out).expect("an output folder");
    let report = std::fs::File::create(out.join(format!("report-{}.txt", steps.join("-"))))
        .expect("a report file");
    // Nothing here runs for long, whatever a page does.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(270));
        std::process::exit(3);
    });
    gpui_platform::application()
        .with_assets(ui::Assets)
        .run(move |cx: &mut App| {
            theme::init(cx).expect("the theme");
            ui::init(cx);
            cx.bind_keys([
                KeyBinding::new("cmd-shift-p", Reserved, None),
                KeyBinding::new("cmd-j", Plain, None),
            ]);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui::Bounds {
                    origin: point(px(100.0), px(80.0)),
                    size: size(px(1000.0), px(700.0)),
                })),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Media gate".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let opened = cx.open_window(options, |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    Gate {
                        content: Content::None,
                        dock_width: 520.0,
                        popover: false,
                        dialog: false,
                        focus,
                        typed: String::new(),
                        reserved: 0,
                        plain: 0,
                        popover_clicks: 0,
                        frames: 0,
                    }
                })
            });
            cx.activate(true);
            cx.spawn(async move |cx| {
                let window = opened.await.expect("a window");
                sleep(cx, 1000).await;
                let number: isize =
                    ns_window().map_or(0, |w| unsafe { msg_send![&*w, windowNumber] });
                let driver = Driver {
                    window,
                    out,
                    number,
                    listeners: listen(),
                    report: RefCell::new(report),
                };
                for step in &steps {
                    driver.say(format!("== {step}"));
                    match step.as_str() {
                        "control" => driver.control(cx).await,
                        "hostile" => driver.hostile(cx).await,
                        "hostile-raw" => driver.hostile_raw(cx).await,
                        "pressed" => driver.pressed_page(cx).await,
                        "hostile-video" => driver.hostile_video(cx, &videos).await,
                        "layout" => driver.layout(cx).await,
                        "loop" => driver.spin(cx).await,
                        "memory" => driver.memory(cx).await,
                        "media" => driver.media(cx, &videos).await,
                        other => driver.say(format!("unknown step {other}")),
                    }
                }
                driver.say("== done");
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
