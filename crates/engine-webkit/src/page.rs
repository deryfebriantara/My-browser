//! Satu halaman: WKWebView beserta observer dan delegate-nya.

use crate::blocker::Blocker;
use crate::delegates::{Delegate, DirtySubframeMap};
use crate::downloads::DownloadCenter;
use crate::emitter::Emitter;
use crate::observer::{KEYS, Observer};
use crate::passwords::{PasswordBridge, SubframeMap, frame_key, frame_origin, url_origin};
use crate::stores::defer_main;
use block2::RcBlock;
use browser_core::drafts::{CHECK as DRAFT_CHECK, DRAFT_HANDLER, DRAFT_WORLD};
use browser_core::engine::{ColorScheme, JsTag, Page, PageEvent, Rect, Secret};
use browser_core::password_scripts::{FILL, PASSWORD_HANDLER, PASSWORD_WORLD};
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions,
    NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSDeviceRGBColorSpace, NSEvent, NSGraphicsContext, NSImage,
    NSImageCompressionFactor, NSMenu, NSMenuItem, NSPDFImageRep, NSRectFill, NSView,
};
use objc2_foundation::{
    NSData, NSDictionary, NSError, NSKeyValueObservingOptions, NSNumber, NSObject,
    NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKMediaCaptureState, WKMediaPlaybackState, WKPDFConfiguration, WKScriptMessage,
    WKScriptMessageHandler, WKSnapshotConfiguration, WKUserContentController, WKWebView, WKWebViewConfiguration,
    WKWebsiteDataStore,
};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use url::Url;

thread_local! {
    /// Referensi lemah ke WKWebView dari page yang sudah dilepas, untuk diagnosis.
    static DROPPED: RefCell<Vec<objc2::rc::Weak<WKWebView>>> = const { RefCell::new(Vec::new()) };
}

/// Jumlah WKWebView dari page yang sudah dilepas tetapi masih hidup.
pub fn dropped_webviews_alive() -> usize {
    DROPPED.with(|d| {
        let mut d = d.borrow_mut();
        d.retain(|w| w.load().is_some());
        d.len()
    })
}

const INITIAL_WIDTH: f64 = 1280.0;
const INITIAL_HEIGHT: f64 = 720.0;

struct WebViewIvars {
    emitter: Emitter,
    inspect_point: Cell<Option<(f64, f64)>>,
}

define_class!(
    /// Subclass ringan `WKWebView` untuk menambahkan item "Inspect Element"
    /// pada menu klik-kanan halaman dengan koordinat titik klik yang akurat.
    #[unsafe(super(WKWebView, NSView, objc2_app_kit::NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBWebView"]
    #[ivars = WebViewIvars]
    struct MBWebView;

    impl MBWebView {
        #[unsafe(method(willOpenMenu:withEvent:))]
        fn will_open_menu(&self, menu: &NSMenu, event: &NSEvent) {
            let _: () = unsafe { msg_send![super(self), willOpenMenu: menu, withEvent: event] };
            let loc = self.convertPoint_fromView(event.locationInWindow(), None);
            let y = if self.isFlipped() { loc.y } else { self.bounds().size.height - loc.y };
            self.ivars().inspect_point.set(Some((loc.x, y)));
            let mtm = MainThreadMarker::from(self);
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str("Inspect Element"),
                    Some(sel!(mbInspectElement:)),
                    &NSString::from_str(""),
                )
            };
            unsafe { item.setTarget(Some(self)) };
            menu.addItem(&item);
        }

        #[unsafe(method(mbInspectElement:))]
        fn inspect_element_action(&self, _sender: Option<&AnyObject>) {
            if let Some((x, y)) = self.ivars().inspect_point.get() {
                self.ivars().emitter.emit(PageEvent::InspectElementAt { x, y });
            }
        }
    }
);

impl MBWebView {
    fn create_webview(
        mtm: MainThreadMarker,
        frame: NSRect,
        config: &WKWebViewConfiguration,
        emitter: Emitter,
    ) -> Retained<WKWebView> {
        let this = Self::alloc(mtm).set_ivars(WebViewIvars { emitter, inspect_point: Cell::new(None) });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame, configuration: config] };
        Retained::into_super(view)
    }
}

pub(crate) struct PageOptions<'a> {
    pub app_name: &'a NSString,
    pub mobile_user_agent: Retained<NSString>,
    pub store: &'a WKWebsiteDataStore,
    pub blocker: Rc<Blocker>,
    pub downloads: Retained<DownloadCenter>,
    pub inspectable: bool,
}

struct DraftBridgeIvars {
    dirty_subframes: DirtySubframeMap,
}

define_class!(
    /// Penerima status draft (`{ dirty: boolean }`) dari `draft_tracker.js` di
    /// content world `DRAFT_WORLD` untuk melacak iframe yang punya teks belum terkirim.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MBDraftBridge"]
    #[ivars = DraftBridgeIvars]
    struct DraftBridge;

    unsafe impl NSObjectProtocol for DraftBridge {}

    unsafe impl WKScriptMessageHandler for DraftBridge {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            objc2::rc::autoreleasepool(|_| {
                let frame = unsafe { message.frameInfo() };
                if unsafe { frame.isMainFrame() } {
                    return;
                }
                let body = unsafe { message.body() };
                let Some(dirty) = parse_dirty_flag(&body) else { return };
                let key = frame_key(&frame);
                let mut map = self.ivars().dirty_subframes.borrow_mut();
                if dirty {
                    map.insert(key, frame);
                } else {
                    map.remove(&key);
                }
            });
        }
    }
);

impl DraftBridge {
    fn new(mtm: MainThreadMarker, dirty_subframes: DirtySubframeMap) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DraftBridgeIvars { dirty_subframes });
        unsafe { msg_send![super(this), init] }
    }
}

fn parse_dirty_flag(body: &AnyObject) -> Option<bool> {
    if let Some(dict) = body.downcast_ref::<NSDictionary<AnyObject, AnyObject>>() {
        let key = NSString::from_str("dirty");
        let val = dict.objectForKey(key.as_ref())?;
        return val.downcast_ref::<NSNumber>().map(|n| n.boolValue());
    }
    if let Some(text) = body.downcast_ref::<NSString>() {
        let value = serde_json::from_str::<serde_json::Value>(&text.to_string()).ok()?;
        return value["dirty"].as_bool();
    }
    body.downcast_ref::<NSNumber>().map(|n| n.boolValue())
}

pub struct WebKitPage {
    webview: Retained<WKWebView>,
    /// User agent Safari iPhone untuk emulasi HP.
    mobile_user_agent: Retained<NSString>,
    observer: Retained<Observer>,
    _delegate: Retained<Delegate>,
    controller: Retained<WKUserContentController>,
    _password_bridge: Retained<PasswordBridge>,
    _draft_bridge: Retained<DraftBridge>,
    dirty_subframes: DirtySubframeMap,
    password_subframes: SubframeMap,
    emitter: Emitter,
    /// Download aktif atau dialog JavaScript yang sedang terbuka dari page ini.
    busy: Rc<Cell<usize>>,
}

/// Jawaban `request_activity` yang sudah datang.
struct ActivityReplies {
    media: Option<bool>,
    draft_remaining: usize,
    draft_found: bool,
    emitter: Emitter,
}

impl ActivityReplies {
    fn finish(cell: &RefCell<Self>) {
        let mut replies = cell.borrow_mut();
        if let Some(media) = replies.media
            && replies.draft_remaining == 0
        {
            replies.media = None;
            let draft = replies.draft_found;
            replies.emitter.emit(PageEvent::Activity { media, draft });
        }
    }
}

impl WebKitPage {
    pub(crate) fn new(mtm: MainThreadMarker, opts: PageOptions<'_>, on_event: Box<dyn Fn(PageEvent)>) -> Self {
        let PageOptions { app_name, mobile_user_agent, store, blocker, downloads, inspectable } = opts;
        objc2::rc::autoreleasepool(|_| {
            let emitter = Emitter::new(on_event);
            let config = unsafe { WKWebViewConfiguration::new(mtm) };
            unsafe {
                config.preferences().setElementFullscreenEnabled(true);
                config.setApplicationNameForUserAgent(Some(app_name));
                config.setWebsiteDataStore(store);
            }
            let controller = unsafe { WKUserContentController::new(mtm) };
            unsafe { config.setUserContentController(&controller) };
            let blocking = blocker.register(&controller);
            let dirty_subframes: DirtySubframeMap = Rc::default();
            let password_subframes: SubframeMap = Rc::default();
            let password_bridge = PasswordBridge::new(mtm, emitter.clone(), password_subframes.clone());
            let draft_bridge = DraftBridge::new(mtm, dirty_subframes.clone());
            unsafe {
                controller.addScriptMessageHandler_contentWorld_name(
                    ProtocolObject::from_ref(&*password_bridge),
                    &WKContentWorld::worldWithName(&NSString::from_str(PASSWORD_WORLD), mtm),
                    &NSString::from_str(PASSWORD_HANDLER),
                );
                controller.addScriptMessageHandler_contentWorld_name(
                    ProtocolObject::from_ref(&*draft_bridge),
                    &WKContentWorld::worldWithName(&NSString::from_str(DRAFT_WORLD), mtm),
                    &NSString::from_str(DRAFT_HANDLER),
                );
            }
            // Ukuran awal seukuran jendela bawaan. Tab latar yang belum pernah
            // tampil tetap di-layout seperti desktop (bukan lebar nol), jadi
            // halaman tidak berubah tata letak saat dibuka dan elemen bisa dibaca
            // lewat MCP. Saat ditampilkan, ukurannya mengikuti area konten.
            let initial = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(INITIAL_WIDTH, INITIAL_HEIGHT));
            let webview = MBWebView::create_webview(mtm, initial, &config, emitter.clone());
            webview.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            unsafe {
                webview.setInspectable(inspectable);
            }

            let busy: Rc<Cell<usize>> = Rc::default();
            let delegate = Delegate::new(
                mtm,
                emitter.clone(),
                blocker,
                controller.clone(),
                blocking,
                downloads,
                busy.clone(),
                dirty_subframes.clone(),
                password_subframes.clone(),
            );
            unsafe {
                webview.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
                webview.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            }

            let observer = Observer::new(mtm, emitter.clone(), &webview);
            for key in KEYS {
                unsafe {
                    webview.addObserver_forKeyPath_options_context(
                        &observer,
                        &NSString::from_str(key),
                        NSKeyValueObservingOptions::New,
                        std::ptr::null_mut(),
                    );
                }
            }

            Self {
                webview,
                mobile_user_agent,
                observer,
                _delegate: delegate,
                controller,
                _password_bridge: password_bridge,
                _draft_bridge: draft_bridge,
                dirty_subframes,
                password_subframes,
                emitter,
                busy,
            }
        })
    }

    /// Apakah Safari Web Inspector diizinkan terhubung ke halaman ini.
    pub fn is_inspectable(&self) -> bool {
        unsafe { self.webview.isInspectable() }
    }

    /// Faktor perbesaran halaman saat ini (`1.0` = 100%).
    pub fn page_zoom(&self) -> f64 {
        unsafe { self.webview.pageZoom() }
    }

    /// Memuat HTML dengan alamat dasar tertentu, seolah-olah halaman dari
    /// situs itu. Dipakai test untuk meniru halaman situs tanpa jaringan.
    pub fn load_html(&self, html: &str, base: &Url) {
        let base = NSURL::URLWithString(&NSString::from_str(base.as_str()));
        unsafe { self.webview.loadHTMLString_baseURL(&NSString::from_str(html), base.as_deref()) };
    }
}

impl Page for WebKitPage {
    type View = Retained<NSView>;

    fn load(&self, url: &Url) {
        let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(url.as_str())) else {
            eprintln!("my-browser: URL tidak bisa dimuat: {url}");
            return;
        };
        unsafe { self.webview.loadRequest(&NSURLRequest::requestWithURL(&nsurl)) };
    }

    fn go_back(&self) {
        unsafe { self.webview.goBack() };
    }

    fn go_forward(&self) {
        unsafe { self.webview.goForward() };
    }

    fn reload(&self) {
        unsafe { self.webview.reload() };
    }

    fn reload_from_origin(&self) {
        unsafe { self.webview.reloadFromOrigin() };
    }

    fn set_zoom(&self, factor: f64) {
        unsafe { self.webview.setPageZoom(factor) };
    }

    fn stop(&self) {
        unsafe { self.webview.stopLoading() };
    }

    fn request_activity(&self) {
        let busy = self.busy.get() > 0
            || unsafe {
                self.webview.cameraCaptureState() == WKMediaCaptureState::Active
                    || self.webview.microphoneCaptureState() == WKMediaCaptureState::Active
            };
        let subframes: Vec<(String, Retained<WKFrameInfo>)> =
            self.dirty_subframes.borrow().iter().map(|(k, f)| (k.clone(), f.clone())).collect();
        // Semua pertanyaan (media, main frame, dan iframe yang tercatat kotor)
        // berjalan bersamaan; event dikirim saat jawaban terakhir datang.
        let replies = Rc::new(RefCell::new(ActivityReplies {
            media: None,
            draft_remaining: 1 + subframes.len(),
            draft_found: false,
            emitter: self.emitter.clone(),
        }));
        let media_replies = replies.clone();
        let media = RcBlock::new(move |state: WKMediaPlaybackState| {
            objc2::rc::autoreleasepool(|_| {
                media_replies.borrow_mut().media = Some(busy || state == WKMediaPlaybackState::Playing);
                ActivityReplies::finish(&media_replies);
            });
        });
        let main_replies = replies.clone();
        let draft = RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
            objc2::rc::autoreleasepool(|_| {
                // Halaman tanpa pelacak (about:blank, gagal dimuat) dianggap tanpa draft.
                let pending = unsafe { result.as_ref() }
                    .and_then(|obj| obj.downcast_ref::<NSNumber>())
                    .is_some_and(|n| n.boolValue());
                {
                    let mut r = main_replies.borrow_mut();
                    r.draft_found |= pending;
                    r.draft_remaining = r.draft_remaining.saturating_sub(1);
                }
                ActivityReplies::finish(&main_replies);
            });
        });
        let mtm = MainThreadMarker::from(&*self.webview);
        let draft_world = unsafe { WKContentWorld::worldWithName(&NSString::from_str(DRAFT_WORLD), mtm) };
        let check_js = NSString::from_str(DRAFT_CHECK);
        unsafe {
            self.webview.requestMediaPlaybackStateWithCompletionHandler(&media);
            self.webview.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &check_js,
                None,
                &draft_world,
                Some(&draft),
            );
        }
        for (key, frame) in subframes {
            let sub_replies = replies.clone();
            let dirty_map = self.dirty_subframes.clone();
            let sub_block = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
                objc2::rc::autoreleasepool(|_| {
                    let pending = unsafe { error.as_ref() }.is_none()
                        && unsafe { result.as_ref() }
                            .and_then(|obj| obj.downcast_ref::<NSNumber>())
                            .is_some_and(|n| n.boolValue());
                    if !pending {
                        dirty_map.borrow_mut().remove(&key);
                    }
                    {
                        let mut r = sub_replies.borrow_mut();
                        r.draft_found |= pending;
                        r.draft_remaining = r.draft_remaining.saturating_sub(1);
                    }
                    ActivityReplies::finish(&sub_replies);
                });
            });
            unsafe {
                self.webview.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &check_js,
                    Some(&frame),
                    &draft_world,
                    Some(&sub_block),
                );
            }
        }
    }

    fn request_number(&self, tag: JsTag, script: &str) {
        let emitter = self.emitter.clone();
        let block = RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
            let value =
                unsafe { result.as_ref() }.and_then(|obj| obj.downcast_ref::<NSNumber>()).map(|n| n.doubleValue());
            emitter.emit(PageEvent::Number { tag, value });
        });
        unsafe {
            self.webview.evaluateJavaScript_completionHandler(&NSString::from_str(script), Some(&block));
        }
    }

    fn run_script(&self, script: &str) {
        unsafe { self.webview.evaluateJavaScript_completionHandler(&NSString::from_str(script), None) };
    }

    fn evaluate(&self, script: &str, reply: Box<dyn FnOnce(Result<String, String>)>) {
        let block = string_reply(reply);
        unsafe {
            self.webview.evaluateJavaScript_completionHandler(&NSString::from_str(script), Some(&block));
        }
    }

    fn evaluate_isolated(&self, script: &str, reply: Box<dyn FnOnce(Result<String, String>)>) {
        let block = string_reply(reply);
        let mtm = MainThreadMarker::from(&*self.webview);
        unsafe {
            self.webview.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(script),
                None,
                &WKContentWorld::worldWithName(&NSString::from_str(PASSWORD_WORLD), mtm),
                Some(&block),
            );
        }
    }

    fn evaluate_async(&self, function_body: &str, reply: Box<dyn FnOnce(Result<String, String>)>) {
        let mtm = MainThreadMarker::from(&*self.webview);
        let world = unsafe { WKContentWorld::pageWorld(mtm) };
        let block = string_reply(reply);
        unsafe {
            self.webview.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(function_body),
                None,
                None,
                &world,
                Some(&block),
            );
        }
    }

    fn snapshot(&self, max_width: f64, reply: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {
        let mtm = MainThreadMarker::from(&*self.webview);
        // Lebar snapshot dalam poin; layar Retina menggandakan pikselnya.
        let scale = self.webview.window().map_or(1.0, |w| w.backingScaleFactor());
        let width = (max_width / scale).min(self.webview.bounds().size.width);
        let config = unsafe { WKSnapshotConfiguration::new(mtm) };
        unsafe { config.setSnapshotWidth(Some(&NSNumber::new_f64(width))) };
        let reply = RefCell::new(Some(reply));
        let block = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            let Some(reply) = reply.borrow_mut().take() else { return };
            objc2::rc::autoreleasepool(|_| {
                let result = match (unsafe { image.as_ref() }, unsafe { error.as_ref() }) {
                    (Some(image), _) => jpeg(image).ok_or_else(|| "gambar tidak bisa diubah ke JPEG".to_string()),
                    (None, Some(error)) => Err(error.localizedDescription().to_string()),
                    (None, None) => Err("snapshot kosong".to_string()),
                };
                reply(result);
            });
        });
        unsafe { self.webview.takeSnapshotWithConfiguration_completionHandler(Some(&config), &block) };
    }

    fn capture(&self, area: Rect, scale: f64, reply: Box<dyn FnOnce(Result<Vec<u8>, String>)>) {
        let mtm = MainThreadMarker::from(&*self.webview);
        // PDF dirender dari pohon render halaman dalam koordinat dokumen, jadi
        // bagian di luar layar ikut tergambar (snapshot biasa hanya viewport).
        let config = unsafe { WKPDFConfiguration::new(mtm) };
        unsafe { config.setRect(NSRect::new(NSPoint::new(area.x, area.y), NSSize::new(area.width, area.height))) };
        let reply = RefCell::new(Some(reply));
        let block = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
            let Some(reply) = reply.borrow_mut().take() else { return };
            objc2::rc::autoreleasepool(|_| {
                let result = match (unsafe { data.as_ref() }, unsafe { error.as_ref() }) {
                    (Some(data), _) => {
                        rasterize(data, scale).ok_or_else(|| "PDF halaman tidak bisa diubah menjadi gambar".to_string())
                    }
                    (None, Some(error)) => Err(error.localizedDescription().to_string()),
                    (None, None) => Err("hasil render kosong".to_string()),
                };
                reply(result);
            });
        });
        unsafe { self.webview.createPDFWithConfiguration_completionHandler(Some(&config), &block) };
    }

    fn set_mobile_user_agent(&self, mobile: bool) {
        let agent = mobile.then_some(&*self.mobile_user_agent);
        unsafe { self.webview.setCustomUserAgent(agent) };
    }

    /// `prefers-color-scheme` di WKWebView mengikuti appearance view-nya.
    fn set_color_scheme(&self, scheme: ColorScheme) {
        let name = match scheme {
            ColorScheme::System => None,
            ColorScheme::Light => Some(unsafe { NSAppearanceNameAqua }),
            ColorScheme::Dark => Some(unsafe { NSAppearanceNameDarkAqua }),
        };
        let appearance = name.and_then(NSAppearance::appearanceNamed);
        self.webview.setAppearance(appearance.as_deref());
    }

    fn fill_login(
        &self,
        origin: &str,
        username: &str,
        password: &Secret,
        reply: Box<dyn FnOnce(Result<String, String>)>,
    ) {
        // Hanya origin http(s) valid yang boleh menerima kredensial.
        if url_origin(origin).as_deref() != Some(origin) {
            defer_main(move || {
                reply(Ok(r#"{"error":"The page moved to another site; the password was not filled."}"#.into()));
            });
            return;
        }

        let mut targets: VecDeque<FillTarget> = VecDeque::new();
        let main_origin =
            unsafe { self.webview.URL() }.and_then(|u| u.absoluteString()).and_then(|s| url_origin(&s.to_string()));
        if main_origin.as_deref() == Some(origin) {
            targets.push_back(None);
        }
        // Kumpulkan hanya subframe yang `securityOrigin`-nya cocok persis dengan `origin`.
        for (key, entry) in self.password_subframes.borrow().iter() {
            if entry.origin == origin && frame_origin(&entry.frame).as_deref() == Some(origin) {
                targets.push_back(Some((key.clone(), entry.frame.clone())));
            }
        }
        if targets.is_empty() {
            defer_main(move || {
                reply(Ok(r#"{"error":"The page moved to another site; the password was not filled."}"#.into()));
            });
            return;
        }

        let state = Rc::new(RefCell::new(FillAttempt {
            webview: Weak::from(&*self.webview),
            subframes: self.password_subframes.clone(),
            origin: origin.to_string(),
            username: username.to_string(),
            password: password.clone(),
            targets,
            last_error: None,
            reply: Some(reply),
        }));
        run_next_fill(state);
    }

    /// Memakai properti privat `_webProcessIdentifier` (hanya dibaca, dicek
    /// dulu keberadaannya) karena WebKit tidak punya API publik untuk pid.
    fn process_id(&self) -> Option<i32> {
        let responds: bool = unsafe { msg_send![&*self.webview, respondsToSelector: sel!(_webProcessIdentifier)] };
        if !responds {
            return None;
        }
        let pid: i32 = unsafe { msg_send![&*self.webview, _webProcessIdentifier] };
        (pid > 0).then_some(pid)
    }

    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.webview.clone())
    }
}

type StringReply = Box<dyn FnOnce(Result<String, String>)>;
type FillTarget = Option<(String, Retained<WKFrameInfo>)>;

/// State percobaan autofill berurutan (frame utama lalu subframe cocok origin).
struct FillAttempt {
    webview: Weak<WKWebView>,
    subframes: SubframeMap,
    origin: String,
    username: String,
    password: Secret,
    targets: VecDeque<FillTarget>,
    last_error: Option<String>,
    reply: Option<StringReply>,
}

fn fill_succeeded(json_text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(json_text)
        .ok()
        .is_some_and(|v| v["filled_password"].as_bool() == Some(true) || v["filled_username"].as_bool() == Some(true))
}

fn finish_fill(state: &RefCell<FillAttempt>, result: Result<String, String>) {
    if let Some(reply) = state.borrow_mut().reply.take() {
        reply(result);
    }
}

fn run_next_fill(state: Rc<RefCell<FillAttempt>>) {
    let next = loop {
        let popped = state.borrow_mut().targets.pop_front();
        match popped {
            None => {
                let fallback = state
                    .borrow_mut()
                    .last_error
                    .take()
                    .unwrap_or_else(|| r#"{"error":"No login fields on this page."}"#.into());
                finish_fill(&state, Ok(fallback));
                return;
            }
            Some(Some((key, frame))) => {
                // Invarian keamanan: jangan pernah kirim kredensial ke frame dengan origin berbeda.
                let expected = state.borrow().origin.clone();
                if frame_origin(&frame).as_deref() != Some(expected.as_str()) {
                    state.borrow().subframes.borrow_mut().remove(&key);
                    continue;
                }
                break Some((key, frame));
            }
            Some(None) => break None,
        }
    };

    let Some(webview) = state.borrow().webview.load() else {
        finish_fill(&state, Err("halaman sudah ditutup".into()));
        return;
    };

    let subframe_key = next.as_ref().map(|(k, _)| k.clone());
    let target_frame = next.as_ref().map(|(_, f)| f.clone());
    let state_cb = state.clone();
    let block = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
        objc2::rc::autoreleasepool(|_| {
            if let Some(error) = unsafe { error.as_ref() } {
                if let Some(ref key) = subframe_key {
                    state_cb.borrow().subframes.borrow_mut().remove(key);
                }
                let has_more = !state_cb.borrow().targets.is_empty();
                if has_more {
                    run_next_fill(state_cb.clone());
                    return;
                }
                let prev = state_cb.borrow_mut().last_error.take();
                match prev {
                    Some(err_json) => finish_fill(&state_cb, Ok(err_json)),
                    None => finish_fill(&state_cb, Err(javascript_error(error))),
                }
                return;
            }
            let text = unsafe { result.as_ref() }
                .and_then(|obj| obj.downcast_ref::<NSString>())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "null".into());
            if fill_succeeded(&text) {
                finish_fill(&state_cb, Ok(text));
                return;
            }
            let has_more = {
                let mut st = state_cb.borrow_mut();
                if st.last_error.is_none() {
                    st.last_error = Some(text);
                }
                !st.targets.is_empty()
            };
            if has_more {
                run_next_fill(state_cb.clone());
            } else {
                let err_json = state_cb
                    .borrow_mut()
                    .last_error
                    .take()
                    .unwrap_or_else(|| r#"{"error":"No login fields on this page."}"#.into());
                finish_fill(&state_cb, Ok(err_json));
            }
        });
    });

    objc2::rc::autoreleasepool(|_| {
        let mtm = MainThreadMarker::from(&*webview);
        let world = unsafe { WKContentWorld::worldWithName(&NSString::from_str(PASSWORD_WORLD), mtm) };
        let st = state.borrow();
        // Nilai dikirim sebagai argumen fungsi, bukan disisipkan ke teks script.
        let keys = [NSString::from_str("origin"), NSString::from_str("username"), NSString::from_str("password")];
        let values = [
            NSString::from_str(&st.origin),
            NSString::from_str(&st.username),
            NSString::from_str(st.password.expose()),
        ];
        let key_refs: Vec<&NSString> = keys.iter().map(|k| &**k).collect();
        let value_refs: Vec<&AnyObject> = values.iter().map(|v| v.as_ref()).collect();
        let arguments = NSDictionary::<NSString, AnyObject>::from_slices(&key_refs, &value_refs);
        drop(st);
        unsafe {
            webview.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(FILL),
                Some(&arguments),
                target_frame.as_deref(),
                &world,
                Some(&block),
            );
        }
    });
}

/// Completion handler JavaScript yang meneruskan hasil string ke `reply`
/// (sekali saja, di dalam autorelease pool).
fn string_reply(reply: Box<dyn FnOnce(Result<String, String>)>) -> RcBlock<dyn Fn(*mut AnyObject, *mut NSError)> {
    let reply = RefCell::new(Some(reply));
    RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
        let Some(reply) = reply.borrow_mut().take() else { return };
        objc2::rc::autoreleasepool(|_| {
            if let Some(error) = unsafe { error.as_ref() } {
                reply(Err(javascript_error(error)));
                return;
            }
            let text = unsafe { result.as_ref() }
                .and_then(|obj| obj.downcast_ref::<NSString>())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "null".into());
            reply(Ok(text));
        });
    })
}

/// Pesan error JavaScript, termasuk pesan exception kalau WebKit menyertakannya.
fn javascript_error(error: &NSError) -> String {
    let message = error
        .userInfo()
        .objectForKey(&NSString::from_str("WKJavaScriptExceptionMessage"))
        .and_then(|m| m.downcast::<NSString>().ok())
        .map(|m| m.to_string());
    match message {
        Some(m) => m,
        None => error.localizedDescription().to_string(),
    }
}

fn jpeg(image: &NSImage) -> Option<Vec<u8>> {
    let tiff = image.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
    encode_jpeg(&rep)
}

/// Menggambar PDF satu halaman ke bitmap `scale` piksel per poin (di atas
/// latar putih), lalu mengubahnya menjadi JPEG.
fn rasterize(pdf: &NSData, scale: f64) -> Option<Vec<u8>> {
    let rep = NSPDFImageRep::imageRepWithData(pdf)?;
    let size = rep.bounds().size;
    let width = (size.width * scale).round().max(1.0);
    let height = (size.height * scale).round().max(1.0);
    // SAFETY: planes null meminta AppKit mengalokasikan buffernya sendiri;
    // 8 bit x 4 sampel RGBA adalah format yang didukung NSGraphicsContext.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    let target = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    NSColor::whiteColor().setFill();
    NSRectFill(target);
    let drawn = rep.drawInRect(target);
    NSGraphicsContext::restoreGraphicsState_class();
    if !drawn {
        return None;
    }
    encode_jpeg(&bitmap)
}

fn encode_jpeg(rep: &NSBitmapImageRep) -> Option<Vec<u8>> {
    let quality = NSNumber::new_f64(0.7);
    let value: &AnyObject = quality.as_ref();
    let properties = NSDictionary::<NSString, AnyObject>::from_slices(&[unsafe { NSImageCompressionFactor }], &[value]);
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &properties) }?;
    Some(data.to_vec())
}

impl Drop for WebKitPage {
    fn drop(&mut self) {
        if std::env::var_os("MYBROWSER_DEBUG").is_some() {
            let count: usize = unsafe { objc2::msg_send![&*self.webview, retainCount] };
            eprintln!("[debug] WebKitPage::drop retainCount WKWebView = {count}");
        }
        self.emitter.kill();
        self.dirty_subframes.borrow_mut().clear();
        self.password_subframes.borrow_mut().clear();
        unsafe {
            self.webview.stopLoading();
            for key in KEYS {
                self.webview.removeObserver_forKeyPath(&self.observer, &NSString::from_str(key));
            }
            self.webview.setNavigationDelegate(None);
            self.webview.setUIDelegate(None);
            let mtm = MainThreadMarker::from(&*self.webview);
            let pw_world = WKContentWorld::worldWithName(&NSString::from_str(PASSWORD_WORLD), mtm);
            self.controller
                .removeScriptMessageHandlerForName_contentWorld(&NSString::from_str(PASSWORD_HANDLER), &pw_world);
            let draft_world = WKContentWorld::worldWithName(&NSString::from_str(DRAFT_WORLD), mtm);
            self.controller
                .removeScriptMessageHandlerForName_contentWorld(&NSString::from_str(DRAFT_HANDLER), &draft_world);
        }
        self.webview.removeFromSuperview();
        DROPPED.with(|d| d.borrow_mut().push(objc2::rc::Weak::from(&*self.webview)));
    }
}
