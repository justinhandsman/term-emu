use crate::theme::{AppThemeState, ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, canvas, div,
};
use serde_json::Value;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use term_core::{
    BrowserBatchStep, BrowserPaneSummary, BrowserPlacement, BrowserResponse,
    BrowserScreenshotResult, PaneId, display_label_for_url, normalize_browser_url,
};

#[derive(Debug, Clone)]
pub enum BrowserPaneEvent {
    Focused(PaneId),
    MetaChanged {
        pane_id: PaneId,
        url: String,
        title: String,
    },
    TogglePip(PaneId),
}

// ── Native macOS WKWebView Child Host ────────────────────────────────────────

#[cfg(target_os = "macos")]
mod native_webview {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{MainThreadMarker, MainThreadOnly, class, msg_send};
    use objc2_app_kit::NSView;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSError, NSNumber, NSObjectNSKeyValueCoding, NSString, NSURL, NSURLRequest};
    use objc2_web_kit::{WKContentWorld, WKWebView, WKWebViewConfiguration};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::Mutex;

    /// Ensures the GPUI `NSView` is AppKit's `firstResponder` on macOS.
    ///
    /// When a child `WKWebView` is hidden/removed or a native panel/system action
    /// shifts responder away from `GPUIView`, AppKit leaves `firstResponder` on
    /// `NSWindow` (which routes every keystroke to `NSWindow::keyDown:` → `NSBeep()`).
    /// Because `GPUIView` does not override `acceptsFirstResponder`, clicks inside GPUI
    /// cannot heal `firstResponder` on their own unless we restore it explicitly.
    ///
    /// When `force` is `false`, a *visible* subview of `GPUIView` (such as an active
    /// `WKWebView` the user clicked into) keeps first responder. When `force` is `true`,
    /// `GPUIView` always reclaims first responder.
    pub fn ensure_gpui_first_responder(window: &gpui_kit::Window, force: bool) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return;
        };
        let gpui_view = appkit.ns_view.as_ptr() as *mut NSView;
        if gpui_view.is_null() {
            return;
        }
        unsafe {
            let ns_window: *mut AnyObject = msg_send![gpui_view, window];
            if ns_window.is_null() {
                return;
            }
            let current: *mut AnyObject = msg_send![ns_window, firstResponder];
            if current == gpui_view.cast::<AnyObject>() {
                return;
            }
            if !force && !current.is_null() {
                let is_view: Bool = msg_send![current, isKindOfClass: class!(NSView)];
                if is_view.as_bool() {
                    let is_descendant: Bool = msg_send![current, isDescendantOf: gpui_view];
                    let hidden: Bool = msg_send![current, isHiddenOrHasHiddenAncestor];
                    if is_descendant.as_bool() && !hidden.as_bool() {
                        return;
                    }
                }
            }
            let _: Bool = msg_send![ns_window, makeFirstResponder: gpui_view];
        }
    }

    pub struct NativeWebView {
        webview: Retained<WKWebView>,
        parent: Retained<NSView>,
    }

    impl NativeWebView {
        fn restore_parent_first_responder(&self) {
            unsafe {
                let parent_ptr: *const NSView = &*self.parent;
                let ns_window: *mut AnyObject = msg_send![parent_ptr, window];
                if ns_window.is_null() {
                    return;
                }
                let current: *mut AnyObject = msg_send![ns_window, firstResponder];
                let should_restore = if current.is_null() || current == ns_window {
                    true
                } else {
                    let is_view: Bool = msg_send![current, isKindOfClass: class!(NSView)];
                    if is_view.as_bool() {
                        let wv_ptr: *const WKWebView = &*self.webview;
                        let is_in_webview: Bool = msg_send![current, isDescendantOf: wv_ptr];
                        is_in_webview.as_bool()
                    } else {
                        false
                    }
                };
                if should_restore {
                    let _: Bool = msg_send![ns_window, makeFirstResponder: parent_ptr];
                }
            }
        }
    }

    impl Drop for NativeWebView {
        fn drop(&mut self) {
            self.webview.setHidden(true);
            self.restore_parent_first_responder();
            self.webview.removeFromSuperview();
            self.restore_parent_first_responder();
        }
    }

    impl NativeWebView {
        pub fn new(window: &gpui_kit::Window, initial_url: &str) -> Result<Self, String> {
            let mtm = MainThreadMarker::new()
                .ok_or_else(|| "WKWebView must be created on the main thread".to_string())?;
            let handle = HasWindowHandle::window_handle(window)
                .map_err(|e| format!("window handle unavailable: {e}"))?;
            let parent_ptr = match handle.as_raw() {
                RawWindowHandle::AppKit(w) => w.ns_view.as_ptr() as *mut NSView,
                _ => return Err("unsupported window handle".to_string()),
            };
            let parent: Retained<NSView> = unsafe {
                let Some(r) = Retained::retain(parent_ptr) else {
                    return Err("null NSView handle".to_string());
                };
                r
            };

            let config = unsafe { WKWebViewConfiguration::new(mtm) };
            unsafe {
                let prefs = config.preferences();
                let yes = NSNumber::new_bool(true);
                let key = NSString::from_str("developerExtrasEnabled");
                prefs.setValue_forKey(Some(&yes), &key);

                // Inject document-start console/error ring buffer capture (200 entries).
                const CONSOLE_HOOK_JS: &str = r#"(function(){
if(window.__termemu_console_installed)return;
window.__termemu_console_installed=true;
var buf=window.__termemu_console=[];
function push(level,args,source){
  try{
    var msg=Array.prototype.slice.call(args).map(function(a){
      if(typeof a==='string')return a;
      try{return JSON.stringify(a);}catch(_){return String(a);}
    }).join(' ');
    buf.push({level:level,message:msg.slice(0,2000),timestamp_ms:Date.now(),source:source||null});
    if(buf.length>200)buf.splice(0,buf.length-200);
  }catch(_){}
}
['log','info','warn','error'].forEach(function(lv){
  var orig=console[lv];
  console[lv]=function(){
    push(lv,arguments,null);
    if(orig)return orig.apply(console,arguments);
  };
});
window.addEventListener('error',function(ev){
  push('error',[ev.message||'Script error'],(ev.filename||'')+':'+(ev.lineno||0));
});
window.addEventListener('unhandledrejection',function(ev){
  var r=ev.reason;
  push('error',['Unhandled rejection: '+(r&&(r.message||r.stack)?(r.message||r.stack):String(r))],'promise');
});
})();"#;
                let src = NSString::from_str(CONSOLE_HOOK_JS);
                let script_alloc: *mut AnyObject = msg_send![class!(WKUserScript), alloc];
                if !script_alloc.is_null() {
                    let injection_time: isize = 0; // WKUserScriptInjectionTimeAtDocumentStart
                    let script: *mut AnyObject = msg_send![
                        script_alloc,
                        initWithSource: &*src,
                        injectionTime: injection_time,
                        forMainFrameOnly: Bool::NO
                    ];
                    if !script.is_null() {
                        let ucc: *mut AnyObject = msg_send![&*config, userContentController];
                        if !ucc.is_null() {
                            let _: () = msg_send![ucc, addUserScript: script];
                        }
                        let _: () = msg_send![script, release];
                    }
                }
            }

            // Use a real desktop default size and start hidden until GPUI layout assigns
            // actual viewport bounds so eager creation never flashes an unpositioned view,
            // while background snapshots still observe realistic layout dimensions.
            let init_frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1024.0, 768.0));
            let webview = unsafe {
                WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), init_frame, &config)
            };
            unsafe {
                webview.setAllowsBackForwardNavigationGestures(true);
            }
            webview.setHidden(true);
            parent.addSubview(&webview);

            let me = Self { webview, parent };
            me.load_url(initial_url);
            Ok(me)
        }

        pub fn load_url(&self, url: &str) {
            let ns_str = NSString::from_str(url);
            if let Some(ns_url) = NSURL::URLWithString(&ns_str) {
                let req = NSURLRequest::requestWithURL(&ns_url);
                unsafe {
                    let _ = self.webview.loadRequest(&req);
                }
            }
        }

        pub fn set_bounds(&self, x: f64, y: f64, width: f64, height: f64) {
            let origin = if self.parent.isFlipped() {
                CGPoint::new(x, y)
            } else {
                let pf = self.parent.frame();
                CGPoint::new(x, (pf.size.height - y - height).max(0.0))
            };
            let rect = CGRect::new(origin, CGSize::new(width.max(1.0), height.max(1.0)));
            self.webview.setFrame(rect);
        }

        pub fn set_visible(&self, visible: bool) {
            self.webview.setHidden(!visible);
            if !visible {
                self.restore_parent_first_responder();
            }
        }

        pub fn go_back(&self) {
            unsafe {
                let _ = self.webview.goBack();
            }
        }

        pub fn go_forward(&self) {
            unsafe {
                let _ = self.webview.goForward();
            }
        }

        pub fn reload(&self) {
            unsafe {
                let _ = self.webview.reload();
            }
        }

        pub fn can_go_back(&self) -> bool {
            unsafe { self.webview.canGoBack() }
        }

        pub fn can_go_forward(&self) -> bool {
            unsafe { self.webview.canGoForward() }
        }

        pub fn is_loading(&self) -> bool {
            unsafe { self.webview.isLoading() }
        }

        pub fn current_url(&self) -> Option<String> {
            unsafe {
                self.webview
                    .URL()
                    .and_then(|u| u.absoluteString())
                    .map(|s| s.to_string())
            }
        }

        pub fn current_title(&self) -> Option<String> {
            unsafe { self.webview.title().map(|s| s.to_string()) }
        }

        pub fn set_zoom(&self, zoom: f64) {
            unsafe {
                self.webview.setPageZoom(zoom);
            }
        }

        pub fn open_devtools(&self) {
            unsafe {
                let inspector: *mut AnyObject = msg_send![&*self.webview, _inspector];
                if !inspector.is_null() {
                    let _: () = msg_send![inspector, show];
                }
            }
        }

        pub fn take_screenshot_png(
            &self,
            pane_id: String,
            on_done: impl FnOnce(Result<term_core::BrowserScreenshotResult, String>) + Send + 'static,
        ) {
            let cb_slot = Mutex::new(Some(on_done));
            let block = RcBlock::new(move |image: *mut AnyObject, err: *mut NSError| {
                let Some(cb) = cb_slot.lock().ok().and_then(|mut g| g.take()) else {
                    return;
                };
                if !err.is_null() {
                    let msg = unsafe { (*err).localizedDescription().to_string() };
                    cb(Err(format!("WKWebView snapshot failed: {msg}")));
                    return;
                }
                if image.is_null() {
                    cb(Err("WKWebView snapshot returned empty image".to_string()));
                    return;
                }
                let result = unsafe {
                    let sz: CGSize = msg_send![image, size];
                    let tiff: *mut AnyObject = msg_send![image, TIFFRepresentation];
                    if tiff.is_null() {
                        Err("Failed to extract TIFFRepresentation from snapshot".to_string())
                    } else {
                        let rep: *mut AnyObject =
                            msg_send![class!(NSBitmapImageRep), imageRepWithData: tiff];
                        if rep.is_null() {
                            Err("Failed to construct NSBitmapImageRep".to_string())
                        } else {
                            let empty_dict: *mut AnyObject =
                                msg_send![class!(NSDictionary), dictionary];
                            // NSBitmapImageFileTypePNG == 4
                            let png_data: *mut AnyObject = msg_send![
                                rep,
                                representationUsingType: 4usize,
                                properties: empty_dict
                            ];
                            if png_data.is_null() {
                                Err("Failed to encode PNG snapshot".to_string())
                            } else {
                                let len: usize = msg_send![png_data, length];
                                let ptr: *const u8 = msg_send![png_data, bytes];
                                if ptr.is_null() || len == 0 {
                                    Err("Encoded PNG snapshot was empty".to_string())
                                } else {
                                    let bytes = std::slice::from_raw_parts(ptr, len);
                                    let temp_path = std::env::temp_dir()
                                        .join(format!("termemu-shot-{}.png", uuid::Uuid::new_v4()));
                                    let saved_path = if std::fs::write(&temp_path, bytes).is_ok() {
                                        Some(temp_path.to_string_lossy().into_owned())
                                    } else {
                                        None
                                    };
                                    Ok(term_core::BrowserScreenshotResult {
                                        pane_id: pane_id.clone(),
                                        mime_type: "image/png".to_string(),
                                        width: sz.width.max(0.0).round() as u32,
                                        height: sz.height.max(0.0).round() as u32,
                                        png_base64: term_core::encode_base64(bytes),
                                        temp_path: saved_path,
                                    })
                                }
                            }
                        }
                    }
                };
                cb(result);
            });
            unsafe {
                let _: () = msg_send![
                    &*self.webview,
                    takeSnapshotWithConfiguration: std::ptr::null::<AnyObject>(),
                    completionHandler: &*block
                ];
            }
        }

        pub fn eval_json(
            &self,
            js_async_body: &str,
            on_done: impl FnOnce(Result<String, String>) + Send + 'static,
        ) {
            let cb_slot = Mutex::new(Some(on_done));
            let block = RcBlock::new(move |val: *mut AnyObject, err: *mut NSError| {
                let Some(cb) = cb_slot.lock().ok().and_then(|mut g| g.take()) else {
                    return;
                };
                if !err.is_null() {
                    let msg = unsafe {
                        let base = (*err).localizedDescription().to_string();
                        let info = (*err).userInfo();
                        let js_msg_key = NSString::from_str("WKJavaScriptExceptionMessage");
                        let js_line_key = NSString::from_str("WKJavaScriptExceptionLineNumber");
                        let js_msg = info.objectForKey(&js_msg_key).map(|obj| {
                            let desc: Retained<NSString> = msg_send![&*obj, description];
                            desc.to_string()
                        });
                        let js_line = info.objectForKey(&js_line_key).map(|obj| {
                            let desc: Retained<NSString> = msg_send![&*obj, description];
                            desc.to_string()
                        });
                        match (js_msg, js_line) {
                            (Some(m), Some(l)) if !m.is_empty() => format!("{m} (line {l})"),
                            (Some(m), _) if !m.is_empty() => m,
                            _ => base,
                        }
                    };
                    cb(Err(msg));
                    return;
                }
                if val.is_null() {
                    cb(Ok(String::new()));
                    return;
                }
                let text = unsafe {
                    let desc: Retained<NSString> = msg_send![val, description];
                    desc.to_string()
                };
                cb(Ok(text));
            });
            let ns_js = NSString::from_str(js_async_body);
            unsafe {
                let mtm = MainThreadMarker::new_unchecked();
                let world = WKContentWorld::pageWorld(mtm);
                self.webview
                    .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                        &ns_js,
                        None,
                        None,
                        &world,
                        Some(&block),
                    );
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod native_webview {
    pub fn ensure_gpui_first_responder(_window: &gpui_kit::Window, _force: bool) {}

    pub struct NativeWebView;
    impl NativeWebView {
        pub fn new(_window: &gpui_kit::Window, _initial_url: &str) -> Result<Self, String> {
            Err("Built-in WebView is currently supported on macOS".to_string())
        }
        pub fn load_url(&self, _url: &str) {}
        pub fn set_bounds(&self, _x: f64, _y: f64, _w: f64, _h: f64) {}
        pub fn set_visible(&self, _visible: bool) {}
        pub fn go_back(&self) {}
        pub fn go_forward(&self) {}
        pub fn reload(&self) {}
        pub fn can_go_back(&self) -> bool {
            false
        }
        pub fn can_go_forward(&self) -> bool {
            false
        }
        pub fn is_loading(&self) -> bool {
            false
        }
        pub fn current_url(&self) -> Option<String> {
            None
        }
        pub fn current_title(&self) -> Option<String> {
            None
        }
        pub fn set_zoom(&self, _zoom: f64) {}
        pub fn open_devtools(&self) {}
        pub fn take_screenshot_png(
            &self,
            _pane_id: String,
            on_done: impl FnOnce(Result<term_core::BrowserScreenshotResult, String>) + Send + 'static,
        ) {
            on_done(Err("WebView screenshots are only supported on macOS".to_string()));
        }
        pub fn eval_json(
            &self,
            _js: &str,
            on_done: impl FnOnce(Result<String, String>) + Send + 'static,
        ) {
            on_done(Err("WebView unavailable on this platform".to_string()));
        }
    }
}

pub(crate) use native_webview::ensure_gpui_first_responder;
use native_webview::NativeWebView;

pub struct BrowserPaneView {
    pub pane_id: PaneId,
    webview: Option<NativeWebView>,
    webview_error: Option<String>,
    pub url: String,
    pub title: String,
    pub loading: bool,
    navigated_at: Instant,
    zoom: f64,
    address_input: Entity<InputState>,
    address_focused: bool,
    viewport_bounds: Rc<Cell<Bounds<Pixels>>>,
    last_applied_bounds: Cell<Option<(f64, f64, f64, f64)>>,
    native_visible: Cell<bool>,
    is_pip: bool,
    last_agent_action: Option<(String, Instant)>,
    focus_handle: FocusHandle,
    poll_wake_tx: smol::channel::Sender<()>,
    _poll_task: gpui_kit::Task<()>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<BrowserPaneEvent> for BrowserPaneView {}

impl Focusable for BrowserPaneView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.address_input.read(cx).focus_handle(cx)
    }
}

impl BrowserPaneView {
    pub fn new(
        pane_id: PaneId,
        initial_url: String,
        is_pip: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let normalized = normalize_browser_url(&initial_url);
        let initial_title = display_label_for_url(&normalized);
        let address_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder("Search or enter URL…");
            st.set_value(normalized.clone(), window, cx);
            st
        });

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &address_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let raw = this.address_input.read(cx).value().to_string();
                    this.navigate(&raw, window, cx);
                }
                InputEvent::Focus => {
                    this.address_focused = true;
                    ensure_gpui_first_responder(window, true);
                    cx.emit(BrowserPaneEvent::Focused(this.pane_id));
                }
                InputEvent::Blur => {
                    this.address_focused = false;
                }
                _ => {}
            },
        ));

        // Poll native WKWebView URL/title/loading state adaptively: ~3Hz while loading/active,
        // ~0.6Hz when idle visible, skip Objective-C queries while hidden, and wake immediately
        // on tab activation or navigate().
        let (poll_wake_tx, poll_wake_rx) = smol::channel::bounded::<()>(1);
        let poll_task = cx.spawn(async move |this, cx| {
            loop {
                let delay_ms = this
                    .read_with(cx, |view, _| {
                        if !view.native_visible.get() {
                            2500
                        } else if view.loading || view.last_agent_action.is_some() {
                            320
                        } else {
                            1500
                        }
                    })
                    .unwrap_or(2500);
                let woke = smol::future::or(
                    async {
                        match poll_wake_rx.recv().await {
                            Ok(()) => Some(()),
                            Err(_) => None,
                        }
                    },
                    async {
                        cx.background_executor()
                            .timer(Duration::from_millis(delay_ms))
                            .await;
                        Some(())
                    },
                )
                .await;
                if woke.is_none() {
                    break;
                }
                while poll_wake_rx.try_recv().is_ok() {}
                let keep = this
                    .update(cx, |view, cx| {
                        if view.native_visible.get() {
                            view.poll_native_meta(cx);
                        }
                    })
                    .is_ok();
                if !keep {
                    break;
                }
            }
        });

        let mut view = Self {
            pane_id,
            webview: None,
            webview_error: None,
            url: normalized,
            title: initial_title,
            loading: true,
            navigated_at: Instant::now(),
            zoom: 1.0,
            address_input,
            address_focused: false,
            viewport_bounds: Rc::new(Cell::new(Bounds::default())),
            last_applied_bounds: Cell::new(None),
            native_visible: Cell::new(true),
            is_pip,
            last_agent_action: None,
            focus_handle: cx.focus_handle(),
            poll_wake_tx,
            _poll_task: poll_task,
            _subs: subs,
        };
        // Mount the native WKWebView eagerly so immediate MCP calls (`browser_open` followed
        // by `browser_snapshot`/`browser_eval`, even on background tabs) never fail with
        // "WebView is still initializing".
        view.ensure_webview(window);
        view
    }

    pub fn set_pip_mode(&mut self, is_pip: bool, cx: &mut Context<Self>) {
        if self.is_pip != is_pip {
            self.is_pip = is_pip;
            self.last_applied_bounds.set(None);
            cx.notify();
        }
    }

    pub fn summary(&self) -> BrowserPaneSummary {
        BrowserPaneSummary {
            pane_id: self.pane_id.0.to_string(),
            url: self.url.clone(),
            title: self.title.clone(),
            mode: if self.is_pip {
                BrowserPlacement::Pip
            } else {
                BrowserPlacement::Pane
            },
            loading: self.loading,
        }
    }

    pub fn mark_agent_action(&mut self, label: impl Into<String>, cx: &mut Context<Self>) {
        self.last_agent_action = Some((label.into(), Instant::now()));
        let _ = self.poll_wake_tx.try_send(());
        cx.notify();
    }

    pub fn set_native_visible(&self, visible: bool) {
        if self.native_visible.get() != visible {
            self.native_visible.set(visible);
            if let Some(wv) = &self.webview {
                // Keep the view hidden until GPUI layout has assigned real viewport bounds.
                wv.set_visible(visible && self.last_applied_bounds.get().is_some());
            }
            if visible {
                let _ = self.poll_wake_tx.try_send(());
            }
        }
    }

    fn ensure_webview(&mut self, window: &mut Window) {
        if self.webview.is_some() || self.webview_error.is_some() {
            return;
        }
        match NativeWebView::new(window, &self.url) {
            Ok(wv) => {
                wv.set_visible(self.native_visible.get() && self.last_applied_bounds.get().is_some());
                self.webview = Some(wv);
            }
            Err(err) => {
                self.webview_error = Some(err);
            }
        }
    }

    fn poll_native_meta(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if let Some(wv) = &self.webview {
            let live_loading = wv.is_loading();
            if live_loading != self.loading {
                self.loading = live_loading;
                changed = true;
            }
            if let Some(live_url) = wv.current_url()
                && !live_url.is_empty()
                && live_url != self.url
            {
                self.url = live_url;
                changed = true;
            }
            if let Some(live_title) = wv.current_title() {
                let trimmed = live_title.trim();
                if !trimmed.is_empty() && trimmed != self.title {
                    self.title = trimmed.to_string();
                    changed = true;
                }
            }
        }
        if let Some((_, at)) = &self.last_agent_action
            && at.elapsed() > Duration::from_secs(4)
        {
            self.last_agent_action = None;
            changed = true;
        }
        if changed {
            cx.emit(BrowserPaneEvent::MetaChanged {
                pane_id: self.pane_id,
                url: self.url.clone(),
                title: self.title.clone(),
            });
            cx.notify();
        }
    }

    fn sync_address_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.address_focused {
            let cur = self.address_input.read(cx).value();
            if cur.as_ref() != self.url.as_str() {
                let u = self.url.clone();
                self.address_input
                    .update(cx, |st, cx| st.set_value(u, window, cx));
            }
        }
    }

    fn sync_webview_bounds(&self) {
        let Some(wv) = &self.webview else {
            return;
        };
        if !self.native_visible.get() {
            return;
        }
        let b = self.viewport_bounds.get();
        let x = f32::from(b.origin.x) as f64;
        let y = f32::from(b.origin.y) as f64;
        let w = (f32::from(b.size.width) as f64).max(1.0);
        let h = (f32::from(b.size.height) as f64).max(1.0);
        if w < 10.0 || h < 10.0 {
            return;
        }
        let next = (x.round(), y.round(), w.round(), h.round());
        let prev = self.last_applied_bounds.get();
        if prev != Some(next) {
            self.last_applied_bounds.set(Some(next));
            wv.set_bounds(next.0, next.1, next.2, next.3);
            if prev.is_none() {
                wv.set_visible(true);
            }
        }
    }

    pub fn navigate(&mut self, raw_url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_webview(window);
        let normalized = normalize_browser_url(raw_url);
        self.url = normalized.clone();
        self.loading = true;
        self.navigated_at = Instant::now();
        self.address_input
            .update(cx, |st, cx| st.set_value(normalized.clone(), window, cx));
        if let Some(wv) = &self.webview {
            wv.load_url(&normalized);
        }
        let _ = self.poll_wake_tx.try_send(());
        cx.emit(BrowserPaneEvent::MetaChanged {
            pane_id: self.pane_id,
            url: self.url.clone(),
            title: self.title.clone(),
        });
        cx.notify();
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(wv) = &self.webview {
            wv.go_back();
        }
        let _ = self.poll_wake_tx.try_send(());
        cx.notify();
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(wv) = &self.webview {
            wv.go_forward();
        }
        let _ = self.poll_wake_tx.try_send(());
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(wv) = &self.webview {
            wv.reload();
        }
        self.loading = true;
        self.navigated_at = Instant::now();
        let _ = self.poll_wake_tx.try_send(());
        cx.notify();
    }

    pub fn open_devtools(&self) {
        if let Some(wv) = &self.webview {
            wv.open_devtools();
        }
    }

    pub fn adjust_zoom(&mut self, delta: f64, cx: &mut Context<Self>) {
        self.zoom = (self.zoom + delta).clamp(0.5, 2.5);
        if let Some(wv) = &self.webview {
            wv.set_zoom(self.zoom);
        }
        cx.notify();
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.zoom = 1.0;
        if let Some(wv) = &self.webview {
            wv.set_zoom(1.0);
        }
        cx.notify();
    }

    pub fn run_js_rpc(
        &mut self,
        action_label: &str,
        js_body: &str,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        self.mark_agent_action(action_label, cx);
        let Some(wv) = &self.webview else {
            let _ = reply_tx.send(BrowserResponse::err(
                self.webview_error
                    .clone()
                    .unwrap_or_else(|| "Browser WebView is still initializing; retry in a moment".to_string()),
            ));
            return;
        };

        let wrapped = format!(
            "try {{\n  const __fn = async function() {{\n{js_body}\n  }};\n  const __v = await __fn();\n  const __val = __v === undefined ? null : __v;\n  try {{\n    return JSON.stringify({{ ok: true, value: __val }});\n  }} catch (_) {{\n    return JSON.stringify({{ ok: true, value: String(__val) }});\n  }}\n}} catch (e) {{\n  return JSON.stringify({{ ok: false, error: String((e && (e.message || e.stack)) ? (e.message || e.stack) : e) }});\n}}"
        );
        wv.eval_json(&wrapped, move |res| {
            let resp = match res {
                Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                    Ok(v) if v.get("ok").and_then(Value::as_bool).unwrap_or(false) => {
                        BrowserResponse::ok(v.get("value").cloned().unwrap_or(Value::Null))
                    }
                    Ok(v) => BrowserResponse::err(
                        v.get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("JavaScript execution failed"),
                    ),
                    Err(_) => BrowserResponse::ok(Value::String(raw)),
                },
                Err(err) => BrowserResponse::err(err),
            };
            let _ = reply_tx.send(resp);
        });
    }

    pub fn rpc_snapshot(
        &mut self,
        max_chars: usize,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let cap = max_chars.clamp(256, 32_000);
        let js = format!(
            r#"
            const selFor = (el) => {{
              if (el.id) return '#' + CSS.escape(el.id);
              const testId = el.getAttribute('data-testid');
              if (testId) return '[data-testid="' + testId.replace(/"/g, '\\"') + '"]';
              const name = el.getAttribute('name');
              if (name) return el.tagName.toLowerCase() + '[name="' + name.replace(/"/g, '\\"') + '"]';
              const aria = el.getAttribute('aria-label');
              if (aria) return el.tagName.toLowerCase() + '[aria-label="' + aria.replace(/"/g, '\\"') + '"]';
              const parts = [];
              let cur = el;
              while (cur && cur.nodeType === 1 && parts.length < 4) {{
                let tag = cur.tagName.toLowerCase();
                const parent = cur.parentElement;
                if (parent) {{
                  const sibs = Array.from(parent.children).filter(c => c.tagName === cur.tagName);
                  if (sibs.length > 1) {{
                    tag += ':nth-of-type(' + (sibs.indexOf(cur) + 1) + ')';
                  }}
                }}
                parts.unshift(tag);
                if (parent && parent.id) {{ parts.unshift('#' + CSS.escape(parent.id)); break; }}
                cur = parent;
              }}
              return parts.join(' > ');
            }};
            const nodes = Array.from(document.querySelectorAll('a[href],button,input,textarea,select,[role="button"],[role="link"]'));
            const elements = [];
            for (const el of nodes) {{
              if (elements.length >= 60) break;
              const r = el.getBoundingClientRect();
              if (r.width === 0 && r.height === 0) continue;
              const txt = (el.innerText || el.value || el.getAttribute('aria-label') || el.getAttribute('placeholder') || '').trim().replace(/\s+/g, ' ').slice(0, 90);
              elements.push({{
                tag: el.tagName.toLowerCase(),
                type: el.getAttribute('type') || undefined,
                text: txt,
                selector: selFor(el),
                href: el.getAttribute('href') || undefined,
              }});
            }}
            const bodyText = ((document.body && document.body.innerText) || '').replace(/\n{{3,}}/g, '\n\n').trim().slice(0, {cap});
            return {{
              title: document.title || '',
              url: location.href,
              readyState: document.readyState,
              scroll: {{ x: Math.round(window.scrollX), y: Math.round(window.scrollY), width: document.documentElement.scrollWidth, height: document.documentElement.scrollHeight }},
              elements,
              text: bodyText,
            }};
            "#
        );
        let should_wait_for_load = self.webview.as_ref().is_some_and(|w| w.is_loading())
            && self.navigated_at.elapsed() < Duration::from_secs(3);
        if should_wait_for_load {
            self.mark_agent_action("Waiting for page", cx);
            cx.spawn(async move |this, cx| {
                let deadline = Instant::now() + Duration::from_millis(2500);
                while Instant::now() < deadline {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let still_loading = this
                        .read_with(cx, |view, _| {
                            view.webview.as_ref().is_some_and(|w| w.is_loading())
                        })
                        .unwrap_or(false);
                    if !still_loading {
                        break;
                    }
                }
                let _ = this.update(cx, |view, cx| {
                    view.run_js_rpc("Reading page", &js, reply_tx, cx);
                });
            })
            .detach();
            return;
        }
        self.run_js_rpc("Reading page", &js, reply_tx, cx);
    }

    pub fn rpc_click(
        &mut self,
        selector: Option<String>,
        text: Option<String>,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".into());
        let txt_json = serde_json::to_string(&text).unwrap_or_else(|_| "null".into());
        let label = selector
            .as_deref()
            .or(text.as_deref())
            .map(|s| format!("Clicking {}", s.chars().take(24).collect::<String>()))
            .unwrap_or_else(|| "Clicking".to_string());
        let js = format!(
            r#"
            const sel = {sel_json};
            const txt = {txt_json};
            let target = sel ? document.querySelector(sel) : null;
            if (!target && txt) {{
              const needle = txt.trim().toLowerCase();
              const cands = Array.from(document.querySelectorAll('button,a,[role="button"],[role="link"],input[type="submit"],label'));
              target = cands.find(el => (el.innerText || el.value || el.getAttribute('aria-label') || '').trim().toLowerCase().includes(needle));
            }}
            if (!target) throw new Error('Element not found for ' + (sel || txt));
            target.scrollIntoView({{ block: 'center', inline: 'center' }});
            if (typeof target.focus === 'function') target.focus();
            target.click();
            return {{ clicked: true, tag: target.tagName.toLowerCase(), text: (target.innerText || target.value || '').trim().slice(0, 80), url: location.href }};
            "#
        );
        self.run_js_rpc(&label, &js, reply_tx, cx);
    }

    pub fn rpc_type(
        &mut self,
        selector: &str,
        text: &str,
        clear: bool,
        submit: bool,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into());
        let txt_json = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
        let js = format!(
            r#"
            const el = document.querySelector({sel_json});
            if (!el) throw new Error('Input not found: ' + {sel_json});
            el.scrollIntoView({{ block: 'center', inline: 'center' }});
            el.focus();
            const nextVal = {clear} ? {txt_json} : ((el.value || '') + {txt_json});
            if (el.isContentEditable) {{
              el.textContent = nextVal;
            }} else {{
              const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
              const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
              if (setter) setter.call(el, nextVal); else el.value = nextVal;
            }}
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            el.dispatchEvent(new Event('change', {{ bubbles: true }}));
            if ({submit}) {{
              el.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', code: 'Enter', bubbles: true }}));
              el.dispatchEvent(new KeyboardEvent('keyup', {{ key: 'Enter', code: 'Enter', bubbles: true }}));
              if (el.form && typeof el.form.requestSubmit === 'function') el.form.requestSubmit();
            }}
            return {{ typed: true, selector: {sel_json}, length: nextVal.length }};
            "#
        );
        self.run_js_rpc("Typing into page", &js, reply_tx, cx);
    }

    pub fn rpc_scroll(
        &mut self,
        dx: f64,
        dy: f64,
        selector: Option<String>,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".into());
        let js = format!(
            r#"
            const sel = {sel_json};
            if (sel) {{
              const el = document.querySelector(sel);
              if (!el) throw new Error('Scroll target not found: ' + sel);
              el.scrollBy({dx}, {dy});
              return {{ x: el.scrollLeft, y: el.scrollTop, width: el.scrollWidth, height: el.scrollHeight }};
            }}
            window.scrollBy({dx}, {dy});
            return {{ x: Math.round(window.scrollX), y: Math.round(window.scrollY), width: document.documentElement.scrollWidth, height: document.documentElement.scrollHeight }};
            "#
        );
        self.run_js_rpc("Scrolling", &js, reply_tx, cx);
    }

    pub fn rpc_eval(
        &mut self,
        script: &str,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let body = build_browser_eval_body(script);
        self.run_js_rpc("Running JS", &body, reply_tx, cx);
    }

    pub fn rpc_screenshot(
        &mut self,
        _full_page: bool,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        self.mark_agent_action("Capturing screenshot", cx);
        let Some(wv) = &self.webview else {
            let _ = reply_tx.send(BrowserResponse::err(
                self.webview_error
                    .clone()
                    .unwrap_or_else(|| "Browser WebView is still initializing".to_string()),
            ));
            return;
        };
        let pid = self.pane_id.0.to_string();
        wv.take_screenshot_png(pid, move |res: Result<BrowserScreenshotResult, String>| {
            let resp = match res {
                Ok(shot) => BrowserResponse::ok(serde_json::to_value(shot).unwrap_or_default()),
                Err(err) => BrowserResponse::err(err),
            };
            let _ = reply_tx.send(resp);
        });
    }

    pub fn rpc_press(
        &mut self,
        key: &str,
        modifiers: &[String],
        selector: Option<String>,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let key_json = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".into());
        let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".into());
        let shift = modifiers.iter().any(|m| m.eq_ignore_ascii_case("shift"));
        let ctrl = modifiers
            .iter()
            .any(|m| m.eq_ignore_ascii_case("control") || m.eq_ignore_ascii_case("ctrl"));
        let alt = modifiers
            .iter()
            .any(|m| m.eq_ignore_ascii_case("alt") || m.eq_ignore_ascii_case("option"));
        let meta = modifiers
            .iter()
            .any(|m| m.eq_ignore_ascii_case("meta") || m.eq_ignore_ascii_case("cmd") || m.eq_ignore_ascii_case("command"));
        let js = format!(
            r#"
            const sel = {sel_json};
            let el = sel ? document.querySelector(sel) : (document.activeElement || document.body);
            if (!el) throw new Error('Press target not found: ' + sel);
            if (typeof el.focus === 'function') el.focus();
            const key = {key_json};
            const opts = {{ key, code: key, bubbles: true, cancelable: true, shiftKey: {shift}, ctrlKey: {ctrl}, altKey: {alt}, metaKey: {meta} }};
            el.dispatchEvent(new KeyboardEvent('keydown', opts));
            if (key.length === 1) el.dispatchEvent(new KeyboardEvent('keypress', opts));
            el.dispatchEvent(new KeyboardEvent('keyup', opts));
            if (key === 'Enter' && el.form && typeof el.form.requestSubmit === 'function') {{
              el.form.requestSubmit();
            }}
            return {{ pressed: true, key, target: el.tagName ? el.tagName.toLowerCase() : 'document' }};
            "#
        );
        self.run_js_rpc(&format!("Pressing {key}"), &js, reply_tx, cx);
    }

    pub fn rpc_select_option(
        &mut self,
        selector: &str,
        value: Option<String>,
        label: Option<String>,
        index: Option<usize>,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into());
        let val_json = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
        let lbl_json = serde_json::to_string(&label).unwrap_or_else(|_| "null".into());
        let idx_json = serde_json::to_string(&index).unwrap_or_else(|_| "null".into());
        let js = format!(
            r#"
            const el = document.querySelector({sel_json});
            if (!el || el.tagName !== 'SELECT') throw new Error('Select element not found: ' + {sel_json});
            const wantVal = {val_json};
            const wantLbl = {lbl_json};
            const wantIdx = {idx_json};
            let matched = -1;
            for (let i = 0; i < el.options.length; i++) {{
              const opt = el.options[i];
              if (wantVal !== null && opt.value === wantVal) {{ matched = i; break; }}
              if (wantLbl !== null && (opt.text || '').trim() === wantLbl.trim()) {{ matched = i; break; }}
              if (wantIdx !== null && i === wantIdx) {{ matched = i; break; }}
            }}
            if (matched < 0) throw new Error('No matching option in ' + {sel_json});
            el.selectedIndex = matched;
            el.dispatchEvent(new Event('input', {{ bubbles: true }}));
            el.dispatchEvent(new Event('change', {{ bubbles: true }}));
            return {{ selected: true, index: matched, value: el.options[matched].value, label: el.options[matched].text }};
            "#
        );
        self.run_js_rpc("Selecting option", &js, reply_tx, cx);
    }

    pub fn rpc_wait_for_selector(
        &mut self,
        selector: &str,
        state: Option<String>,
        timeout_ms: u64,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into());
        let state_str = state
            .as_deref()
            .unwrap_or("visible")
            .to_ascii_lowercase();
        let state_json = serde_json::to_string(&state_str).unwrap_or_else(|_| "\"visible\"".into());
        let cap_ms = timeout_ms.clamp(100, 25_000);
        let js = format!(
            r#"
            const sel = {sel_json};
            const want = {state_json};
            const deadline = Date.now() + {cap_ms};
            const check = () => {{
              const el = document.querySelector(sel);
              if (want === 'attached') return !!el;
              if (want === 'hidden') {{
                if (!el) return true;
                const r = el.getBoundingClientRect();
                const cs = getComputedStyle(el);
                return r.width === 0 || r.height === 0 || cs.visibility === 'hidden' || cs.display === 'none';
              }}
              if (!el) return false;
              const r = el.getBoundingClientRect();
              const cs = getComputedStyle(el);
              return r.width > 0 && r.height > 0 && cs.visibility !== 'hidden' && cs.display !== 'none';
            }};
            while (!check()) {{
              if (Date.now() >= deadline) {{
                throw new Error('Timed out after {cap_ms}ms waiting for selector ' + sel + ' (' + want + ')');
              }}
              await new Promise(r => setTimeout(r, 80));
            }}
            const el = document.querySelector(sel);
            return {{ matched: true, selector: sel, state: want, text: el ? (el.innerText || el.value || '').trim().slice(0, 120) : '' }};
            "#
        );
        self.run_js_rpc("Waiting for selector", &js, reply_tx, cx);
    }

    pub fn rpc_console(
        &mut self,
        clear: bool,
        level: Option<String>,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let lvl_json = serde_json::to_string(&level.unwrap_or_else(|| "all".into()))
            .unwrap_or_else(|_| "\"all\"".into());
        let js = format!(
            r#"
            const buf = Array.isArray(window.__termemu_console) ? window.__termemu_console : [];
            const want = {lvl_json}.toLowerCase();
            const entries = (want === 'all' || !want) ? buf.slice() : buf.filter(e => (e.level || '').toLowerCase() === want);
            if ({clear} && Array.isArray(window.__termemu_console)) {{
              window.__termemu_console.length = 0;
            }}
            return {{ count: entries.length, entries }};
            "#
        );
        self.run_js_rpc("Reading console", &js, reply_tx, cx);
    }

    pub fn rpc_batch(
        &mut self,
        steps: Vec<BrowserBatchStep>,
        reply_tx: mpsc::Sender<BrowserResponse>,
        cx: &mut Context<Self>,
    ) {
        let steps_json = serde_json::to_string(&steps).unwrap_or_else(|_| "[]".into());
        let js = format!(
            r#"
            const steps = {steps_json};
            const results = [];
            for (let idx = 0; idx < steps.length; idx++) {{
              const s = steps[idx];
              const op = s.op;
              if (op === 'navigate') {{
                location.href = s.url;
                results.push({{ index: idx, op, ok: true, url: s.url }});
              }} else if (op === 'click') {{
                let t = s.selector ? document.querySelector(s.selector) : null;
                if (!t && s.text) {{
                  const needle = s.text.trim().toLowerCase();
                  t = Array.from(document.querySelectorAll('button,a,[role="button"],[role="link"],input[type="submit"],label'))
                    .find(el => (el.innerText || el.value || el.getAttribute('aria-label') || '').trim().toLowerCase().includes(needle));
                }}
                if (!t) throw new Error('Step ' + idx + ' click: element not found');
                t.scrollIntoView({{ block: 'center', inline: 'center' }});
                if (typeof t.focus === 'function') t.focus();
                t.click();
                results.push({{ index: idx, op, ok: true }});
              }} else if (op === 'type') {{
                const el = document.querySelector(s.selector);
                if (!el) throw new Error('Step ' + idx + ' type: input not found: ' + s.selector);
                el.focus();
                const nextVal = (s.clear !== false) ? s.text : ((el.value || '') + s.text);
                if (el.isContentEditable) el.textContent = nextVal;
                else {{
                  const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
                  const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
                  if (setter) setter.call(el, nextVal); else el.value = nextVal;
                }}
                el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                if (s.submit && el.form && typeof el.form.requestSubmit === 'function') el.form.requestSubmit();
                results.push({{ index: idx, op, ok: true, length: nextVal.length }});
              }} else if (op === 'press') {{
                const el = s.selector ? document.querySelector(s.selector) : (document.activeElement || document.body);
                if (!el) throw new Error('Step ' + idx + ' press: target not found');
                if (typeof el.focus === 'function') el.focus();
                const mods = (s.modifiers || []).map(m => m.toLowerCase());
                const opts = {{ key: s.key, code: s.key, bubbles: true, cancelable: true, shiftKey: mods.includes('shift'), ctrlKey: mods.includes('control')||mods.includes('ctrl'), altKey: mods.includes('alt'), metaKey: mods.includes('meta')||mods.includes('cmd') }};
                el.dispatchEvent(new KeyboardEvent('keydown', opts));
                el.dispatchEvent(new KeyboardEvent('keyup', opts));
                results.push({{ index: idx, op, ok: true, key: s.key }});
              }} else if (op === 'select_option') {{
                const el = document.querySelector(s.selector);
                if (!el || el.tagName !== 'SELECT') throw new Error('Step ' + idx + ' select_option: select not found');
                let matched = -1;
                for (let i = 0; i < el.options.length; i++) {{
                  const o = el.options[i];
                  if (s.value != null && o.value === s.value) {{ matched = i; break; }}
                  if (s.label != null && (o.text || '').trim() === s.label.trim()) {{ matched = i; break; }}
                  if (s.index != null && i === s.index) {{ matched = i; break; }}
                }}
                if (matched < 0) throw new Error('Step ' + idx + ' select_option: option not found');
                el.selectedIndex = matched;
                el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                results.push({{ index: idx, op, ok: true, value: el.options[matched].value }});
              }} else if (op === 'scroll') {{
                const dx = s.dx || 0, dy = (s.dy != null ? s.dy : 400);
                if (s.selector) {{
                  const el = document.querySelector(s.selector);
                  if (!el) throw new Error('Step ' + idx + ' scroll: target not found');
                  el.scrollBy(dx, dy);
                }} else window.scrollBy(dx, dy);
                results.push({{ index: idx, op, ok: true }});
              }} else if (op === 'wait_for_selector') {{
                const want = (s.state || 'visible').toLowerCase();
                const deadline = Date.now() + Math.min(Math.max(s.timeout_ms || 5000, 100), 25000);
                const ready = () => {{
                  const el = document.querySelector(s.selector);
                  if (want === 'attached') return !!el;
                  if (want === 'hidden') return !el || el.getBoundingClientRect().width === 0;
                  return !!el && el.getBoundingClientRect().width > 0 && el.getBoundingClientRect().height > 0;
                }};
                while (!ready()) {{
                  if (Date.now() >= deadline) throw new Error('Step ' + idx + ' wait_for_selector timed out: ' + s.selector);
                  await new Promise(r => setTimeout(r, 80));
                }}
                results.push({{ index: idx, op, ok: true }});
              }} else if (op === 'snapshot') {{
                const cap = Math.min(Math.max(s.max_chars || 2000, 256), 16000);
                results.push({{ index: idx, op, ok: true, title: document.title || '', url: location.href, text: ((document.body && document.body.innerText) || '').trim().slice(0, cap) }});
              }} else if (op === 'eval') {{
                const fn = new Function('return (async () => {{ ' + s.script + ' }})()');
                const val = await fn();
                results.push({{ index: idx, op, ok: true, value: val === undefined ? null : val }});
              }} else if (op === 'screenshot') {{
                results.push({{ index: idx, op, ok: true, note: 'Call browser screenshot op directly for PNG capture' }});
              }}
            }}
            return {{ completed: results.length, results }};
            "#
        );
        self.run_js_rpc("Running browser batch", &js, reply_tx, cx);
    }

    pub fn autofill_credentials(
        &mut self,
        username: &str,
        password: &str,
        cx: &mut Context<Self>,
    ) {
        let (tx, _rx) = mpsc::channel();
        let user_json = serde_json::to_string(username).unwrap_or_else(|_| "\"\"".into());
        let pass_json = serde_json::to_string(password).unwrap_or_else(|_| "\"\"".into());
        let js = format!(
            r#"
            const setVal = (el, val) => {{
              if (!el || !val) return false;
              const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
              if (setter) setter.call(el, val); else el.value = val;
              el.dispatchEvent(new Event('input', {{ bubbles: true }}));
              el.dispatchEvent(new Event('change', {{ bubbles: true }}));
              return true;
            }};
            const pw = document.querySelector('input[type="password"]');
            const user = document.querySelector('input[type="email"], input[autocomplete="username"], input[name*="user" i], input[name*="email" i], input[name*="login" i], input[type="text"]');
            return {{ filledUser: setVal(user, {user_json}), filledPassword: setVal(pw, {pass_json}) }};
            "#
        );
        self.run_js_rpc("Vault autofill", &js, tx, cx);
    }

    fn open_in_external_browser(&self) {
        let _ = std::process::Command::new("open").arg(&self.url).spawn();
    }
}

impl Render for BrowserPaneView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_webview(window);
        self.sync_address_bar(window, cx);
        self.sync_webview_bounds();

        let tokens: ThemeTokens = cx.global::<AppThemeState>().tokens.clone();
        let is_dark = tokens.is_dark;
        let is_https = self.url.starts_with("https://");
        let is_pip = self.is_pip;
        let pane_id = self.pane_id;
        let hover_bg = tokens.hover_bg;
        let active_agent_label = self
            .last_agent_action
            .as_ref()
            .filter(|(_, at)| at.elapsed() <= Duration::from_secs(4))
            .map(|(lbl, _)| lbl.clone());

        let bounds_writer = Rc::clone(&self.viewport_bounds);
        let bounds_canvas = canvas(
            move |bounds, _window, _cx| {
                bounds_writer.set(bounds);
            },
            |_bounds, _, _window, _cx| {},
        )
        .size_full();

        let can_back = self
            .webview
            .as_ref()
            .is_some_and(|w| w.can_go_back());
        let can_fwd = self
            .webview
            .as_ref()
            .is_some_and(|w| w.can_go_forward());

        let url_pill_bg = if is_dark {
            Hsla::white().opacity(0.055)
        } else {
            Hsla::black().opacity(0.045)
        };

        div()
            .id(SharedString::from(format!("browser-pane-{}", pane_id.0)))
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().background)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, window, cx| {
                if ev.keystroke.modifiers.platform
                    && !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && ev.keystroke.key.eq_ignore_ascii_case("l")
                {
                    ensure_gpui_first_responder(window, true);
                    let fh = this.address_input.read(cx).focus_handle(cx);
                    window.focus(&fh, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    ensure_gpui_first_responder(window, true);
                    cx.emit(BrowserPaneEvent::Focused(this.pane_id));
                }),
            )
            // Meridian-inspired minimal browser chrome toolbar
            .child(
                div()
                    .h(px(34.0))
                    .flex_none()
                    .px(px(7.0))
                    .bg(tokens.pane_header_bg)
                    .border_b_1()
                    .border_color(tokens.border_subtle)
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        Button::new(SharedString::from(format!("br-back-{}", pane_id.0)))
                            .icon(IconName::ArrowLeft)
                            .ghost()
                            .xsmall()
                            .opacity(if can_back { 1.0 } else { 0.4 })
                            .on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("br-fwd-{}", pane_id.0)))
                            .icon(IconName::ArrowRight)
                            .ghost()
                            .xsmall()
                            .opacity(if can_fwd { 1.0 } else { 0.4 })
                            .on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("br-reload-{}", pane_id.0)))
                            .icon(IconName::RefreshCw)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(7.0))
                            .bg(url_pill_bg)
                            .border_1()
                            .border_color(if self.address_focused {
                                tokens.accent.opacity(0.65)
                            } else {
                                tokens.border_subtle
                            })
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                Icon::new(if is_https {
                                    IconName::Lock
                                } else {
                                    IconName::Globe
                                })
                                .size(px(11.0))
                                .flex_none()
                                .text_color(if is_https {
                                    rgb_hex(0x4ADE80)
                                } else {
                                    tokens.text_faint
                                }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&self.address_input).xsmall().appearance(false)),
                            ),
                    )
                    .when_some(active_agent_label, |el, lbl| {
                        el.child(
                            div()
                                .flex_none()
                                .h(px(20.0))
                                .px(px(7.0))
                                .rounded_full()
                                .bg(tokens.accent.opacity(0.16))
                                .border_1()
                                .border_color(tokens.accent.opacity(0.45))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.accent)
                                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(tokens.accent))
                                .child(lbl),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("br-dev-{}", pane_id.0)))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(|w, cx| Tooltip::new("Web Inspector / DevTools").build(w, cx))
                            .on_click(cx.listener(|this, _, _, _| this.open_devtools()))
                            .child(
                                Icon::new(IconName::Code)
                                    .size(px(11.5))
                                    .text_color(tokens.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("br-pip-{}", pane_id.0)))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .when(is_pip, |d| d.bg(tokens.accent.opacity(0.16)))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(move |w, cx| {
                                Tooltip::new(if is_pip {
                                    "Dock back into split pane"
                                } else {
                                    "Float on top (Picture-in-Picture)"
                                })
                                .build(w, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.emit(BrowserPaneEvent::TogglePip(this.pane_id));
                            }))
                            .child(
                                Icon::new(IconName::PictureInPicture2)
                                    .size(px(12.0))
                                    .text_color(if is_pip {
                                        tokens.accent
                                    } else {
                                        tokens.text_muted
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("br-ext-{}", pane_id.0)))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(|w, cx| Tooltip::new("Open in default browser").build(w, cx))
                            .on_click(cx.listener(|this, _, _, _| this.open_in_external_browser()))
                            .child(
                                Icon::new(IconName::ExternalLink)
                                    .size(px(11.0))
                                    .text_color(tokens.text_muted),
                            ),
                    ),
            )
            // Native WKWebView viewport host
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(cx.theme().background)
                    .child(bounds_canvas)
                    .when_some(self.webview_error.clone(), |el, err| {
                        el.child(
                            div()
                                .absolute()
                                .inset_0()
                                .p(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.0))
                                .text_color(tokens.text_muted)
                                .child(err),
                        )
                    }),
            )
    }
}

/// Returns true when `expr` is a single parenthesized IIFE expression such as
/// `(async () => { ... })()`, `(() => { ... })()`, or `(function() { ... }())`.
fn is_single_iife_expression(expr: &str) -> bool {
    let bytes = expr.as_bytes();
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return false;
    }
    let mut depth: i32 = 0;
    let mut in_quote: Option<u8> = None;
    let mut escaped = false;
    let mut first_close_idx: Option<usize> = None;

    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = in_quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                in_quote = None;
            }
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => in_quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    first_close_idx = Some(i);
                    break;
                }
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }

    let Some(close_idx) = first_close_idx else {
        return false;
    };
    if close_idx == bytes.len() - 1 {
        // Entire script is one balanced `(...)` expression (e.g. `(function(){...}())`).
        return true;
    }
    // Otherwise allow a single trailing call `(...)` (e.g. `(async () => { ... })()`).
    let tail = expr[close_idx + 1..].trim_start();
    if !tail.starts_with('(') || !tail.ends_with(')') {
        return false;
    }
    let mut tail_depth: i32 = 0;
    let mut tail_quote: Option<u8> = None;
    let mut tail_escaped = false;
    let mut tail_close: Option<usize> = None;
    for (i, &b) in tail.as_bytes().iter().enumerate() {
        if let Some(q) = tail_quote {
            if tail_escaped {
                tail_escaped = false;
            } else if b == b'\\' {
                tail_escaped = true;
            } else if b == q {
                tail_quote = None;
            }
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => tail_quote = Some(b),
            b'(' => tail_depth += 1,
            b')' => {
                tail_depth -= 1;
                if tail_depth == 0 {
                    tail_close = Some(i);
                    break;
                }
                if tail_depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    tail_close == Some(tail.len() - 1)
}

/// Converts a user/agent `browser_eval` script into an async function body that
/// returns (and awaits) expressions and multi-line IIFEs while preserving statement blocks.
fn build_browser_eval_body(script: &str) -> String {
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return "return null;".to_string();
    }
    let stmt_prefixes = [
        "return ",
        "return;",
        "const ",
        "let ",
        "var ",
        "if ",
        "if(",
        "for ",
        "for(",
        "while ",
        "while(",
        "try ",
        "try{",
        "throw ",
        "switch ",
        "switch(",
        "function ",
        "async function ",
        "class ",
    ];
    if stmt_prefixes.iter().any(|p| trimmed.starts_with(p)) {
        return trimmed.to_string();
    }
    let no_semi = trimmed.strip_suffix(';').unwrap_or(trimmed).trim_end();
    if !trimmed.contains('\n') {
        if no_semi.contains(';') {
            return trimmed.to_string();
        }
        return format!("return await ({no_semi});");
    }
    if is_single_iife_expression(no_semi) {
        return format!("return await ({no_semi});");
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_browser_eval_body_handles_expressions_iifes_and_statements() {
        assert_eq!(
            build_browser_eval_body("document.title"),
            "return await (document.title);"
        );
        assert_eq!(
            build_browser_eval_body("fetch('/api').then(r => r.json());"),
            "return await (fetch('/api').then(r => r.json()));"
        );
        let async_iife = "(async () => {\n  const r = await fetch('/x');\n  return r.status;\n})();";
        assert_eq!(
            build_browser_eval_body(async_iife),
            "return await ((async () => {\n  const r = await fetch('/x');\n  return r.status;\n})());"
        );
        let sync_iife = "(function() {\n  return 42;\n}())";
        assert_eq!(
            build_browser_eval_body(sync_iife),
            "return await ((function() {\n  return 42;\n}()));"
        );
        let stmts = "const els = document.querySelectorAll('a');\nreturn els.length;";
        assert_eq!(build_browser_eval_body(stmts), stmts);
        let two_calls = "(a());\n(b());";
        assert_eq!(build_browser_eval_body(two_calls), two_calls);
        assert_eq!(build_browser_eval_body("return 1 + 2;"), "return 1 + 2;");
        assert_eq!(build_browser_eval_body("   "), "return null;");
    }
}
