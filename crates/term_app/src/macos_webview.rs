#![allow(unexpected_cfgs)]

use gpui::{Bounds, Keystroke, Pixels, Window};
use std::path::PathBuf;

#[cfg(target_os = "macos")]
use block::ConcreteBlock;
#[cfg(target_os = "macos")]
use cocoa::base::{id, nil};
#[cfg(target_os = "macos")]
use cocoa::foundation::{NSPoint, NSRect, NSSize, NSString};
#[cfg(target_os = "macos")]
use objc::runtime::{BOOL, Class, NO, YES};
#[cfg(target_os = "macos")]
use objc::{msg_send, sel, sel_impl};
#[cfg(target_os = "macos")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "macos")]
use std::cell::RefCell;
#[cfg(target_os = "macos")]
use std::ffi::CStr;
#[cfg(target_os = "macos")]
use std::os::raw::c_char;

#[cfg(target_os = "macos")]
mod studio;
#[cfg(target_os = "macos")]
pub(crate) use studio::studio_navigation_class;

#[cfg(target_os = "macos")]
#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

#[cfg(target_os = "macos")]
const SAFARI_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";

/// Returns whether native embedded `WKWebView` rendering is available on this platform.
pub const fn is_native_webview_supported() -> bool {
    cfg!(target_os = "macos")
}

/// AppKit frame rectangle in `parent_view` logical point coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppKitFrame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl AppKitFrame {
    pub fn approx_eq(self, other: Self) -> bool {
        (self.x - other.x).abs() < 0.25
            && (self.y - other.y).abs() < 0.25
            && (self.width - other.width).abs() < 0.25
            && (self.height - other.height).abs() < 0.25
    }
}

/// Converts GPUI top-left window-relative `Bounds<Pixels>` into AppKit `NSView` frame
/// coordinates for a parent view of height `parent_height`.
pub fn compute_appkit_frame(
    gpui_bounds: Bounds<Pixels>,
    parent_height: f64,
    parent_is_flipped: bool,
) -> AppKitFrame {
    let x = f64::from(f32::from(gpui_bounds.origin.x));
    let gpui_y = f64::from(f32::from(gpui_bounds.origin.y));
    let width = f64::from(f32::from(gpui_bounds.size.width)).max(0.0);
    let height = f64::from(f32::from(gpui_bounds.size.height)).max(0.0);
    let y = if parent_is_flipped {
        gpui_y
    } else {
        parent_height - (gpui_y + height)
    };
    AppKitFrame {
        x,
        y,
        width,
        height,
    }
}

pub type ScreenshotResultCallback = Box<dyn FnOnce(Result<(u32, u32), String>)>;

/// Snapshot of live `WKWebView` navigation and progress properties.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeWebViewState {
    pub url: Option<String>,
    pub title: Option<String>,
    pub is_loading: bool,
    pub estimated_progress: f64,
    pub can_go_back: bool,
    pub can_go_forward: bool,
}

#[cfg(target_os = "macos")]
pub(crate) struct OwnedNsObject(pub(crate) id);

#[cfg(target_os = "macos")]
impl OwnedNsObject {
    pub(crate) unsafe fn from_str(text: &str) -> Option<Self> {
        let obj = unsafe { NSString::alloc(nil).init_str(text) };
        if obj.is_null() { None } else { Some(Self(obj)) }
    }
}

#[cfg(target_os = "macos")]
impl Drop for OwnedNsObject {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _: () = msg_send![self.0, release];
            }
            self.0 = nil;
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) unsafe fn ns_string_to_rust(ns_str: id) -> Option<String> {
    if ns_str.is_null() {
        return None;
    }
    let ptr: *const c_char = unsafe { msg_send![ns_str, UTF8String] };
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned())
}

#[cfg(target_os = "macos")]
pub(crate) fn extract_parent_ns_view(window: &Window) -> Option<id> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => {
            let view = appkit.ns_view.as_ptr() as id;
            if view.is_null() { None } else { Some(view) }
        }
        _ => None,
    }
}

/// Safe ergonomic wrapper around a macOS `WKWebView` attached as a child `NSView`
/// of GPUI's native window content view.
#[cfg(target_os = "macos")]
pub struct NativeWebView {
    webview: id,
    last_frame: Option<AppKitFrame>,
    last_page_zoom: f64,
    visible: bool,
}

#[cfg(target_os = "macos")]
impl NativeWebView {
    pub fn attach(window: &Window) -> Option<Self> {
        let parent_view = extract_parent_ns_view(window)?;
        let config_cls = Class::get("WKWebViewConfiguration")?;
        let webview_cls = Class::get("WKWebView")?;

        unsafe {
            let config_alloc: id = msg_send![config_cls, alloc];
            let config: id = msg_send![config_alloc, init];
            if config.is_null() {
                return None;
            }

            let webpage_prefs: id = msg_send![config, defaultWebpagePreferences];
            if !webpage_prefs.is_null() {
                let _: () = msg_send![webpage_prefs, setAllowsContentJavaScript: YES];
            }

            let prefs: id = msg_send![config, preferences];
            if !prefs.is_null() {
                let _: () = msg_send![prefs, setJavaScriptCanOpenWindowsAutomatically: YES];
                if let (Some(key), Some(num_cls)) = (
                    OwnedNsObject::from_str("developerExtrasEnabled"),
                    Class::get("NSNumber"),
                ) {
                    let yes_num: id = msg_send![num_cls, numberWithBool: YES];
                    if !yes_num.is_null() {
                        let _: () = msg_send![prefs, setValue: yes_num forKey: key.0];
                    }
                }
            }

            let zero_rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
            let webview_alloc: id = msg_send![webview_cls, alloc];
            let webview: id =
                msg_send![webview_alloc, initWithFrame: zero_rect configuration: config];
            let _: () = msg_send![config, release];
            if webview.is_null() {
                return None;
            }

            let _: () = msg_send![webview, setAllowsBackForwardNavigationGestures: YES];
            if let Some(ua) = OwnedNsObject::from_str(SAFARI_USER_AGENT) {
                let _: () = msg_send![webview, setCustomUserAgent: ua.0];
            }

            let _: () = msg_send![webview, setWantsLayer: YES];
            let layer: id = msg_send![webview, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setMasksToBounds: YES];
                let _: () = msg_send![layer, setCornerRadius: 0.0_f64];
            }

            let _: () = msg_send![webview, setHidden: YES];
            let _: () = msg_send![parent_view, addSubview: webview];

            Some(Self {
                webview,
                last_frame: None,
                last_page_zoom: 1.0,
                visible: false,
            })
        }
    }

    pub fn set_frame(&mut self, gpui_bounds: Bounds<Pixels>, parent_window: &Window) {
        if self.webview.is_null() {
            return;
        }
        let Some(parent) = extract_parent_ns_view(parent_window) else {
            return;
        };
        unsafe {
            let parent_bounds: NSRect = msg_send![parent, bounds];
            let is_flipped: BOOL = msg_send![parent, isFlipped];
            let next = compute_appkit_frame(
                gpui_bounds,
                parent_bounds.size.height,
                is_flipped != NO,
            );
            if !self.last_frame.is_some_and(|prev| prev.approx_eq(next)) {
                self.last_frame = Some(next);
                let rect = NSRect::new(
                    NSPoint::new(next.x, next.y),
                    NSSize::new(next.width, next.height),
                );
                let _: () = msg_send![self.webview, setFrame: rect];
            }
            let target_zoom = f64::from(crate::theme::app_zoom());
            if (target_zoom - self.last_page_zoom).abs() > 0.005 {
                let can_zoom: BOOL =
                    msg_send![self.webview, respondsToSelector: sel!(setPageZoom:)];
                if can_zoom != NO {
                    let _: () = msg_send![self.webview, setPageZoom: target_zoom];
                }
                self.last_page_zoom = target_zoom;
            }
        }
    }

    fn resign_first_responder_if_needed(&self) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            let superview: id = msg_send![self.webview, superview];
            let ns_window: id = msg_send![self.webview, window];
            if superview.is_null() || ns_window.is_null() {
                return;
            }
            let first_resp: id = msg_send![ns_window, firstResponder];
            if first_resp.is_null() {
                return;
            }
            let owns_responder = if first_resp == self.webview {
                true
            } else if let Some(view_cls) = Class::get("NSView") {
                let is_view: BOOL = msg_send![first_resp, isKindOfClass: view_cls];
                if is_view != NO {
                    let is_descendant: BOOL =
                        msg_send![first_resp, isDescendantOf: self.webview];
                    is_descendant != NO
                } else {
                    false
                }
            } else {
                false
            };
            if owns_responder {
                let _: BOOL = msg_send![ns_window, makeFirstResponder: superview];
            }
        }
    }

    pub fn ensure_nonzero_frame(&mut self) {
        if self.webview.is_null() {
            return;
        }
        if let Some(frame) = self.last_frame
            && frame.width >= 32.0
            && frame.height >= 32.0
        {
            return;
        }
        let fallback = AppKitFrame {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 800.0,
        };
        self.last_frame = Some(fallback);
        unsafe {
            let rect = NSRect::new(
                NSPoint::new(fallback.x, fallback.y),
                NSSize::new(fallback.width, fallback.height),
            );
            let _: () = msg_send![self.webview, setFrame: rect];
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.webview.is_null() || self.visible == visible {
            return;
        }
        self.visible = visible;
        let hidden: BOOL = if visible { NO } else { YES };
        if !visible {
            self.resign_first_responder_if_needed();
        }
        unsafe {
            let _: () = msg_send![self.webview, setHidden: hidden];
        }
    }

    pub fn load_url(&mut self, url: &str) -> bool {
        if self.webview.is_null() {
            return false;
        }
        let (Some(url_cls), Some(req_cls)) =
            (Class::get("NSURL"), Class::get("NSURLRequest"))
        else {
            return false;
        };
        unsafe {
            let Some(ns_str) = OwnedNsObject::from_str(url) else {
                return false;
            };
            let ns_url: id = msg_send![url_cls, URLWithString: ns_str.0];
            if ns_url.is_null() {
                return false;
            }
            let request: id = msg_send![req_cls, requestWithURL: ns_url];
            if request.is_null() {
                return false;
            }
            let _: id = msg_send![self.webview, loadRequest: request];
            true
        }
    }

    pub fn load_html_string(&mut self, html: &str, base_url: Option<&str>) -> bool {
        if self.webview.is_null() {
            return false;
        }
        unsafe {
            let Some(ns_html) = OwnedNsObject::from_str(html) else {
                return false;
            };
            let ns_base: id = if let Some(base) = base_url.filter(|s| !s.trim().is_empty()) {
                if let (Some(url_cls), Some(ns_base_str)) =
                    (Class::get("NSURL"), OwnedNsObject::from_str(base))
                {
                    msg_send![url_cls, URLWithString: ns_base_str.0]
                } else {
                    nil
                }
            } else {
                nil
            };
            let _: id = msg_send![self.webview, loadHTMLString: ns_html.0 baseURL: ns_base];
            true
        }
    }

    pub fn set_draws_background(&self, draws: bool) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            if let (Some(key), Some(num_cls)) = (
                OwnedNsObject::from_str("drawsBackground"),
                Class::get("NSNumber"),
            ) {
                let flag: BOOL = if draws { YES } else { NO };
                let num: id = msg_send![num_cls, numberWithBool: flag];
                if !num.is_null() {
                    let _: () = msg_send![self.webview, setValue: num forKey: key.0];
                }
            }
        }
    }

    pub fn go_back(&self) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            let _: id = msg_send![self.webview, goBack];
        }
    }

    pub fn go_forward(&self) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            let _: id = msg_send![self.webview, goForward];
        }
    }

    pub fn reload(&self) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            let _: id = msg_send![self.webview, reload];
        }
    }

    #[allow(dead_code)]
    pub fn stop_loading(&self) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![self.webview, stopLoading];
        }
    }

    pub fn current_state(&self) -> NativeWebViewState {
        if self.webview.is_null() {
            return NativeWebViewState::default();
        }
        unsafe {
            let ns_url: id = msg_send![self.webview, URL];
            let url = if !ns_url.is_null() {
                let abs: id = msg_send![ns_url, absoluteString];
                ns_string_to_rust(abs)
            } else {
                None
            };
            let ns_title: id = msg_send![self.webview, title];
            let title = ns_string_to_rust(ns_title);
            let is_loading: BOOL = msg_send![self.webview, isLoading];
            let estimated_progress: f64 = msg_send![self.webview, estimatedProgress];
            let can_go_back: BOOL = msg_send![self.webview, canGoBack];
            let can_go_forward: BOOL = msg_send![self.webview, canGoForward];

            let clamped_progress = if estimated_progress.is_finite() {
                estimated_progress.clamp(0.0, 1.0)
            } else {
                0.0
            };

            NativeWebViewState {
                url,
                title,
                is_loading: is_loading != NO,
                estimated_progress: clamped_progress,
                can_go_back: can_go_back != NO,
                can_go_forward: can_go_forward != NO,
            }
        }
    }

    pub fn eval_js(&self, script: &str) {
        if self.webview.is_null() {
            return;
        }
        unsafe {
            let Some(ns_script) = OwnedNsObject::from_str(script) else {
                return;
            };
            let _: () = msg_send![self.webview, evaluateJavaScript: ns_script.0 completionHandler: nil];
        }
    }

    pub fn eval_js_string(&self, script: &str, on_result: Box<dyn FnOnce(Option<String>)>) {
        if self.webview.is_null() {
            on_result(None);
            return;
        }
        unsafe {
            let Some(ns_script) = OwnedNsObject::from_str(script) else {
                on_result(None);
                return;
            };
            let callback_cell = RefCell::new(Some(on_result));
            let block = ConcreteBlock::new(move |result: id, error: id| {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let value = if error.is_null() && !result.is_null() {
                        if let Some(ns_str_cls) = Class::get("NSString") {
                            let is_str: BOOL = msg_send![result, isKindOfClass: ns_str_cls];
                            if is_str != NO {
                                ns_string_to_rust(result)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(cb) = callback_cell.borrow_mut().take() {
                        cb(value);
                    }
                }));
            })
            .copy();
            let _: () = msg_send![
                self.webview,
                evaluateJavaScript: ns_script.0
                completionHandler: &*block
            ];
        }
    }

    pub fn eval_js_result(
        &self,
        script: &str,
        on_result: Box<dyn FnOnce(Result<String, String>)>,
    ) {
        if self.webview.is_null() {
            on_result(Err("native WKWebView is not initialized".to_string()));
            return;
        }
        unsafe {
            let Some(ns_script) = OwnedNsObject::from_str(script) else {
                on_result(Err("failed to allocate NSString for JS script".to_string()));
                return;
            };
            let callback_cell = RefCell::new(Some(on_result));
            let block = ConcreteBlock::new(move |result: id, error: id| {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let outcome = if !error.is_null() {
                        let desc: id = msg_send![error, localizedDescription];
                        let msg = ns_string_to_rust(desc)
                            .unwrap_or_else(|| "JavaScript evaluation error".to_string());
                        Err(msg)
                    } else if result.is_null() {
                        Ok("null".to_string())
                    } else if let Some(ns_str_cls) = Class::get("NSString")
                        && {
                            let is_str: BOOL = msg_send![result, isKindOfClass: ns_str_cls];
                            is_str != NO
                        }
                    {
                        Ok(ns_string_to_rust(result).unwrap_or_default())
                    } else {
                        let desc: id = msg_send![result, description];
                        Ok(ns_string_to_rust(desc).unwrap_or_default())
                    };
                    if let Some(cb) = callback_cell.borrow_mut().take() {
                        cb(outcome);
                    }
                }));
            })
            .copy();
            let _: () = msg_send![
                self.webview,
                evaluateJavaScript: ns_script.0
                completionHandler: &*block
            ];
        }
    }

    pub fn take_screenshot_png(
        &self,
        out_path: PathBuf,
        on_result: ScreenshotResultCallback,
    ) {
        if self.webview.is_null() {
            on_result(Err("native WKWebView is not initialized".to_string()));
            return;
        }
        unsafe {
            let callback_cell = RefCell::new(Some(on_result));
            let block = ConcreteBlock::new(move |image: id, error: id| {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let outcome: Result<(u32, u32), String> = (|| {
                        if !error.is_null() {
                            let desc: id = msg_send![error, localizedDescription];
                            let msg = ns_string_to_rust(desc)
                                .unwrap_or_else(|| "WKWebView snapshot failed".to_string());
                            return Err(msg);
                        }
                        if image.is_null() {
                            return Err("WKWebView returned empty snapshot image".to_string());
                        }
                        let tiff: id = msg_send![image, TIFFRepresentation];
                        if tiff.is_null() {
                            return Err("failed to encode snapshot TIFF representation".to_string());
                        }
                        let rep_cls = Class::get("NSBitmapImageRep")
                            .ok_or_else(|| "NSBitmapImageRep class unavailable".to_string())?;
                        let rep: id = msg_send![rep_cls, imageRepWithData: tiff];
                        if rep.is_null() {
                            return Err("failed to construct NSBitmapImageRep".to_string());
                        }
                        let width: isize = msg_send![rep, pixelsWide];
                        let height: isize = msg_send![rep, pixelsHigh];
                        let dict_cls = Class::get("NSDictionary")
                            .ok_or_else(|| "NSDictionary class unavailable".to_string())?;
                        let props: id = msg_send![dict_cls, dictionary];
                        // NSBitmapImageFileTypePNG = 4
                        let png_data: id =
                            msg_send![rep, representationUsingType: 4_usize properties: props];
                        if png_data.is_null() {
                            return Err("failed to encode PNG screenshot".to_string());
                        }
                        let ptr: *const u8 = msg_send![png_data, bytes];
                        let len: usize = msg_send![png_data, length];
                        if ptr.is_null() || len == 0 {
                            return Err("PNG screenshot buffer was empty".to_string());
                        }
                        let slice = std::slice::from_raw_parts(ptr, len);
                        if let Some(parent) = out_path.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| format!("failed to create screenshot dir: {e}"))?;
                        }
                        let tmp = out_path.with_extension(format!(
                            "tmp-{}-{}.png",
                            std::process::id(),
                            term_core::now_unix_ms()
                        ));
                        std::fs::write(&tmp, slice)
                            .map_err(|e| format!("failed to write screenshot: {e}"))?;
                        std::fs::rename(&tmp, &out_path).map_err(|e| {
                            let _ = std::fs::remove_file(&tmp);
                            format!("failed to move screenshot into place: {e}")
                        })?;
                        Ok((width.max(0) as u32, height.max(0) as u32))
                    })();
                    if let Some(cb) = callback_cell.borrow_mut().take() {
                        cb(outcome);
                    }
                }));
            })
            .copy();
            let _: () = msg_send![
                self.webview,
                takeSnapshotWithConfiguration: nil
                completionHandler: &*block
            ];
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for NativeWebView {
    fn drop(&mut self) {
        if !self.webview.is_null() {
            self.resign_first_responder_if_needed();
            unsafe {
                let _: () = msg_send![self.webview, stopLoading];
                let _: () = msg_send![self.webview, setHidden: YES];
                let _: () = msg_send![self.webview, removeFromSuperview];
                let _: () = msg_send![self.webview, release];
            }
            self.webview = nil;
        }
    }
}

/// Standard macOS editing actions routed directly to a focused native `WKWebView`
/// when AppKit's first responder is inside an embedded webview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebViewEditAction {
    Copy,
    Cut,
    Paste,
    PasteAsPlainText,
    SelectAll,
    Undo,
    Redo,
}

/// Maps a GPUI keystroke to a native macOS `WKWebView` editing command when it
/// matches a standard Command-based clipboard/selection/undo shortcut.
pub fn webview_edit_action_for_keystroke(keystroke: &Keystroke) -> Option<WebViewEditAction> {
    let m = &keystroke.modifiers;
    if !m.platform || m.control || m.function {
        return None;
    }
    let key = keystroke.key.to_ascii_lowercase();
    match key.as_str() {
        "c" if !m.shift && !m.alt => Some(WebViewEditAction::Copy),
        "x" if !m.shift && !m.alt => Some(WebViewEditAction::Cut),
        "v" if !m.shift && !m.alt => Some(WebViewEditAction::Paste),
        // Support both Chrome/Arc (Cmd+Shift+V) and Safari/macOS (Cmd+Opt+Shift+V) plain-text paste.
        "v" if m.shift => Some(WebViewEditAction::PasteAsPlainText),
        "a" if !m.shift && !m.alt => Some(WebViewEditAction::SelectAll),
        "z" if !m.shift && !m.alt => Some(WebViewEditAction::Undo),
        "z" if m.shift && !m.alt => Some(WebViewEditAction::Redo),
        _ => None,
    }
}

/// Restores AppKit first responder to GPUI's host `NSView` so GPUI inputs/terminals receive
/// keyboard events cleanly after a user interacts with a native `WKWebView`.
#[cfg(target_os = "macos")]
pub fn focus_parent_window_view(window: &Window) {
    let Some(parent_view) = extract_parent_ns_view(window) else {
        return;
    };
    unsafe {
        let ns_window: id = msg_send![parent_view, window];
        if !ns_window.is_null() {
            let first_resp: id = msg_send![ns_window, firstResponder];
            if first_resp != parent_view {
                let _: BOOL = msg_send![ns_window, makeFirstResponder: parent_view];
            }
        }
    }
}

/// Returns `(first_responder, owning_wkwebview)` if `ns_window`'s AppKit `firstResponder`
/// is a visible `WKWebView` or a descendant `NSView` inside one.
#[cfg(target_os = "macos")]
unsafe fn active_webview_responder_in_ns_window(ns_window: id) -> Option<(id, id)> {
    if ns_window.is_null() {
        return None;
    }
    let browser_classes = [Class::get("WKWebView"), Class::get("EmuABKitSurfaceView")];
    let view_cls = Class::get("NSView")?;
    unsafe {
        let first_resp: id = msg_send![ns_window, firstResponder];
        if first_resp.is_null() {
            return None;
        }
        let is_view: BOOL = msg_send![first_resp, isKindOfClass: view_cls];
        if is_view == NO {
            return None;
        }
        let mut cur = first_resp;
        while !cur.is_null() {
            if browser_classes.iter().flatten().any(|&class| {
                let matches: BOOL = msg_send![cur, isKindOfClass: class];
                matches != NO
            }) {
                let hidden: BOOL = msg_send![cur, isHiddenOrHasHiddenAncestor];
                if hidden != NO {
                    return None;
                }
                return Some((first_resp, cur));
            }
            cur = msg_send![cur, superview];
        }
        None
    }
}

/// Returns `(first_responder, owning_wkwebview)` if the window's AppKit `firstResponder`
/// is a visible `WKWebView` or a descendant `NSView` inside one.
#[cfg(target_os = "macos")]
unsafe fn active_webview_responder(window: &Window) -> Option<(id, id)> {
    let parent_view = extract_parent_ns_view(window)?;
    unsafe {
        let ns_window: id = msg_send![parent_view, window];
        active_webview_responder_in_ns_window(ns_window)
    }
}

/// Walks `superview` from `first_resp` up to `webview` (inclusive) looking for a view
/// that responds to `selector`, never crossing out into GPUI's host view or app delegate.
#[cfg(target_os = "macos")]
unsafe fn find_view_up_to_webview(
    first_resp: id,
    webview: id,
    selector: objc::runtime::Sel,
) -> Option<id> {
    let mut cur = first_resp;
    while !cur.is_null() {
        let responds: BOOL = unsafe { msg_send![cur, respondsToSelector: selector] };
        if responds != NO {
            return Some(cur);
        }
        if cur == webview {
            break;
        }
        cur = unsafe { msg_send![cur, superview] };
    }
    None
}

#[cfg(target_os = "macos")]
unsafe fn dispatch_edit_action_to_webview(
    first_resp: id,
    webview: id,
    action: WebViewEditAction,
) {
    unsafe {
        let send_via_nsapp = |selector: objc::runtime::Sel| -> bool {
            if let Some(app_cls) = Class::get("NSApplication") {
                let app: id = msg_send![app_cls, sharedApplication];
                if !app.is_null() {
                    let handled: BOOL =
                        msg_send![app, sendAction: selector to: nil from: nil];
                    if handled != NO {
                        return true;
                    }
                }
            }
            false
        };

        match action {
            WebViewEditAction::Copy => {
                if !send_via_nsapp(sel!(copy:))
                    && let Some(target) = find_view_up_to_webview(first_resp, webview, sel!(copy:))
                {
                    let _: () = msg_send![target, copy: nil];
                }
            }
            WebViewEditAction::Cut => {
                if !send_via_nsapp(sel!(cut:))
                    && let Some(target) = find_view_up_to_webview(first_resp, webview, sel!(cut:))
                {
                    let _: () = msg_send![target, cut: nil];
                }
            }
            WebViewEditAction::Paste => {
                if !send_via_nsapp(sel!(paste:))
                    && let Some(target) = find_view_up_to_webview(first_resp, webview, sel!(paste:))
                {
                    let _: () = msg_send![target, paste: nil];
                }
            }
            WebViewEditAction::PasteAsPlainText => {
                if !send_via_nsapp(sel!(pasteAsPlainText:)) {
                    if let Some(target) =
                        find_view_up_to_webview(first_resp, webview, sel!(pasteAsPlainText:))
                    {
                        let _: () = msg_send![target, pasteAsPlainText: nil];
                    } else if !send_via_nsapp(sel!(paste:))
                        && let Some(target) =
                            find_view_up_to_webview(first_resp, webview, sel!(paste:))
                    {
                        let _: () = msg_send![target, paste: nil];
                    }
                }
            }
            WebViewEditAction::SelectAll => {
                if !send_via_nsapp(sel!(selectAll:))
                    && let Some(target) =
                        find_view_up_to_webview(first_resp, webview, sel!(selectAll:))
                {
                    let _: () = msg_send![target, selectAll: nil];
                }
            }
            WebViewEditAction::Undo => {
                if !send_via_nsapp(sel!(undo:)) {
                    if let Some(target) = find_view_up_to_webview(first_resp, webview, sel!(undo:))
                    {
                        let _: () = msg_send![target, undo: nil];
                    } else {
                        let undo_mgr: id = msg_send![webview, undoManager];
                        if !undo_mgr.is_null() {
                            let can_undo: BOOL = msg_send![undo_mgr, canUndo];
                            if can_undo != NO {
                                let _: () = msg_send![undo_mgr, undo];
                            }
                        }
                    }
                }
            }
            WebViewEditAction::Redo => {
                if !send_via_nsapp(sel!(redo:)) {
                    if let Some(target) = find_view_up_to_webview(first_resp, webview, sel!(redo:))
                    {
                        let _: () = msg_send![target, redo: nil];
                    } else {
                        let undo_mgr: id = msg_send![webview, undoManager];
                        if !undo_mgr.is_null() {
                            let can_redo: BOOL = msg_send![undo_mgr, canRedo];
                            if can_redo != NO {
                                let _: () = msg_send![undo_mgr, redo];
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Maps raw macOS AppKit `NSEventModifierFlags` + `charactersIgnoringModifiers` to a
/// standard `WKWebView` editing action (`Cmd+C/X/V/A/Z/Shift+Z`, plain-text paste).
pub fn webview_edit_action_for_macos_flags(
    modifier_flags: u64,
    chars_ignoring_modifiers: &str,
) -> Option<WebViewEditAction> {
    const SHIFT: u64 = 1 << 17;
    const CONTROL: u64 = 1 << 18;
    const OPTION: u64 = 1 << 19;
    const COMMAND: u64 = 1 << 20;

    if (modifier_flags & COMMAND) == 0 || (modifier_flags & CONTROL) != 0 {
        return None;
    }
    let has_shift = (modifier_flags & SHIFT) != 0;
    let has_option = (modifier_flags & OPTION) != 0;
    let key = chars_ignoring_modifiers.to_ascii_lowercase();
    match key.as_str() {
        "c" if !has_shift && !has_option => Some(WebViewEditAction::Copy),
        "x" if !has_shift && !has_option => Some(WebViewEditAction::Cut),
        "v" if !has_shift && !has_option => Some(WebViewEditAction::Paste),
        "v" if has_shift => Some(WebViewEditAction::PasteAsPlainText),
        "a" if !has_shift && !has_option => Some(WebViewEditAction::SelectAll),
        "z" if !has_shift && !has_option => Some(WebViewEditAction::Undo),
        "z" if has_shift && !has_option => Some(WebViewEditAction::Redo),
        _ => None,
    }
}

/// Installs a process-wide macOS `NSEvent` local keyDown monitor once so `Cmd+C/X/V/A/Z`
/// are routed directly to any focused `WKWebView` BEFORE GPUI's custom `NSMenu`
/// `performKeyEquivalent:` intercepts or drops them.
#[cfg(target_os = "macos")]
pub fn install_webview_key_monitor() {
    use std::sync::Once;
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let Some(event_cls) = Class::get("NSEvent") else {
            return;
        };
        // NSEventMaskKeyDown = 1 << 10
        const NS_EVENT_MASK_KEY_DOWN: u64 = 1 << 10;
        let handler = ConcreteBlock::new(move |event: id| -> id {
            if event.is_null() {
                return event;
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                let flags: u64 = msg_send![event, modifierFlags];
                let ns_chars: id = msg_send![event, charactersIgnoringModifiers];
                let Some(chars) = ns_string_to_rust(ns_chars) else {
                    return event;
                };
                let Some(action) = webview_edit_action_for_macos_flags(flags, &chars) else {
                    return event;
                };
                let mut ns_window: id = msg_send![event, window];
                if ns_window.is_null()
                    && let Some(app_cls) = Class::get("NSApplication")
                {
                    let app: id = msg_send![app_cls, sharedApplication];
                    if !app.is_null() {
                        ns_window = msg_send![app, keyWindow];
                    }
                }
                let Some((first_resp, webview)) =
                    active_webview_responder_in_ns_window(ns_window)
                else {
                    return event;
                };
                dispatch_edit_action_to_webview(first_resp, webview, action);
                nil
            }));
            result.unwrap_or(event)
        })
        .copy();
        unsafe {
            let monitor: id = msg_send![
                event_cls,
                addLocalMonitorForEventsMatchingMask: NS_EVENT_MASK_KEY_DOWN
                handler: &*handler
            ];
            // Intentionally keep the monitor retained for the lifetime of the application.
            let _ = monitor;
        }
    });
}

/// Dispatches a specific editing action to a focused embedded `WKWebView` if one currently
/// owns AppKit's `firstResponder` (used by menu bar `Edit -> Copy/Paste/Cut/Select All`).
#[cfg(target_os = "macos")]
pub fn dispatch_webview_edit_action(window: &Window, action: WebViewEditAction) -> bool {
    unsafe {
        let Some((first_resp, webview)) = active_webview_responder(window) else {
            return false;
        };
        dispatch_edit_action_to_webview(first_resp, webview, action);
        true
    }
}

/// Dispatches standard editing shortcuts (`Cmd+C/X/V/A/Z/Shift+Z`, plain-text paste) directly
/// to a focused embedded `WKWebView` so GPUI's `performKeyEquivalent:` handler and stale GPUI
/// focus handles never swallow or misroute clipboard commands meant for Meridian webpages.
///
/// Returns `true` when the keystroke was handled for a focused `WKWebView` and should not
/// propagate to GPUI keybindings or views.
#[cfg(target_os = "macos")]
pub fn handle_webview_keystroke(window: &Window, keystroke: &Keystroke) -> bool {
    let Some(action) = webview_edit_action_for_keystroke(keystroke) else {
        return false;
    };
    dispatch_webview_edit_action(window, action)
}

/// Non-macOS fallback stub so non-macOS builds compile cleanly with zero warnings.
#[cfg(not(target_os = "macos"))]
pub fn install_webview_key_monitor() {}

/// Non-macOS fallback stub so non-macOS builds compile cleanly with zero warnings.
#[cfg(not(target_os = "macos"))]
pub fn dispatch_webview_edit_action(_window: &Window, _action: WebViewEditAction) -> bool {
    false
}

/// Non-macOS fallback stub so non-macOS builds compile cleanly with zero warnings.
#[cfg(not(target_os = "macos"))]
pub fn handle_webview_keystroke(_window: &Window, _keystroke: &Keystroke) -> bool {
    false
}

/// Non-macOS fallback stub so non-macOS builds compile cleanly with zero warnings.
#[cfg(not(target_os = "macos"))]
pub fn focus_parent_window_view(_window: &Window) {}

/// Non-macOS fallback stub so non-macOS builds compile cleanly with zero warnings.
#[cfg(not(target_os = "macos"))]
pub struct NativeWebView;

#[cfg(not(target_os = "macos"))]
impl NativeWebView {
    pub(crate) fn set_studio_message_handler(&mut self, _callback: Box<dyn Fn(String)>) {}

    pub fn attach(_window: &Window) -> Option<Self> {
        None
    }

    pub fn set_frame(&mut self, _gpui_bounds: Bounds<Pixels>, _parent_window: &Window) {}

    pub fn ensure_nonzero_frame(&mut self) {}

    pub fn set_visible(&mut self, _visible: bool) {}

    pub fn load_url(&mut self, _url: &str) -> bool {
        false
    }

    pub fn load_html_string(&mut self, _html: &str, _base_url: Option<&str>) -> bool {
        false
    }

    pub fn set_draws_background(&self, _draws: bool) {}

    pub fn go_back(&self) {}

    pub fn go_forward(&self) {}

    pub fn reload(&self) {}

    #[allow(dead_code)]
    pub fn stop_loading(&self) {}

    pub fn current_state(&self) -> NativeWebViewState {
        NativeWebViewState::default()
    }

    pub fn eval_js(&self, _script: &str) {}

    pub fn eval_js_string(&self, _script: &str, on_result: Box<dyn FnOnce(Option<String>)>) {
        on_result(None);
    }

    pub fn eval_js_result(
        &self,
        _script: &str,
        on_result: Box<dyn FnOnce(Result<String, String>)>,
    ) {
        on_result(Err("native WKWebView is not supported on this platform".to_string()));
    }

    pub fn take_screenshot_png(
        &self,
        _out_path: PathBuf,
        on_result: ScreenshotResultCallback,
    ) {
        on_result(Err("native screenshots require macOS WKWebView".to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    #[test]
    fn compute_appkit_frame_handles_flipped_and_unflipped_parent_views() {
        let gpui_bounds = Bounds {
            origin: point(px(220.0), px(108.0)),
            size: size(px(860.0), px(640.0)),
        };

        // Flipped NSView (top-left origin): y matches GPUI y directly
        let flipped = compute_appkit_frame(gpui_bounds, 820.0, true);
        assert_eq!(
            flipped,
            AppKitFrame {
                x: 220.0,
                y: 108.0,
                width: 860.0,
                height: 640.0,
            }
        );

        // Standard AppKit NSView (bottom-left origin): y = parent_height - (gpui_y + height)
        let unflipped = compute_appkit_frame(gpui_bounds, 820.0, false);
        assert_eq!(
            unflipped,
            AppKitFrame {
                x: 220.0,
                y: 72.0,
                width: 860.0,
                height: 640.0,
            }
        );
    }

    #[test]
    fn compute_appkit_frame_clamps_negative_sizes_and_approx_eq_absorbs_jitter() {
        let negative_bounds = Bounds {
            origin: point(px(12.0), px(40.0)),
            size: size(px(-5.0), px(-10.0)),
        };
        let frame = compute_appkit_frame(negative_bounds, 500.0, false);
        assert_eq!(frame.width, 0.0);
        assert_eq!(frame.height, 0.0);
        assert_eq!(frame.y, 460.0);

        let a = AppKitFrame {
            x: 100.0,
            y: 50.0,
            width: 800.0,
            height: 600.0,
        };
        let b = AppKitFrame {
            x: 100.1,
            y: 50.2,
            width: 799.9,
            height: 600.1,
        };
        let c = AppKitFrame {
            x: 101.0,
            y: 50.0,
            width: 800.0,
            height: 600.0,
        };
        assert!(a.approx_eq(b));
        assert!(!a.approx_eq(c));
    }

    #[test]
    fn webview_edit_action_matches_standard_clipboard_and_undo_shortcuts() {
        let parse = |s: &'static str| Keystroke::parse(s).expect("valid test keystroke");

        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-c")),
            Some(WebViewEditAction::Copy)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-x")),
            Some(WebViewEditAction::Cut)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-v")),
            Some(WebViewEditAction::Paste)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-shift-v")),
            Some(WebViewEditAction::PasteAsPlainText)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-alt-shift-v")),
            Some(WebViewEditAction::PasteAsPlainText)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-a")),
            Some(WebViewEditAction::SelectAll)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-z")),
            Some(WebViewEditAction::Undo)
        );
        assert_eq!(
            webview_edit_action_for_keystroke(&parse("cmd-shift-z")),
            Some(WebViewEditAction::Redo)
        );

        // Non-editing or extra-modifier browser/workspace shortcuts must pass through to GPUI.
        assert_eq!(webview_edit_action_for_keystroke(&parse("cmd-shift-c")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("cmd-shift-a")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("cmd-shift-x")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("cmd-l")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("cmd-t")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("cmd-w")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("ctrl-c")), None);
        assert_eq!(webview_edit_action_for_keystroke(&parse("c")), None);
    }

    #[test]
    fn macos_flags_map_standard_webview_edit_actions() {
        const SHIFT: u64 = 1 << 17;
        const CONTROL: u64 = 1 << 18;
        const OPTION: u64 = 1 << 19;
        const COMMAND: u64 = 1 << 20;

        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND, "c"),
            Some(WebViewEditAction::Copy)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND, "v"),
            Some(WebViewEditAction::Paste)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND | SHIFT, "V"),
            Some(WebViewEditAction::PasteAsPlainText)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND | SHIFT | OPTION, "v"),
            Some(WebViewEditAction::PasteAsPlainText)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND, "x"),
            Some(WebViewEditAction::Cut)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND, "a"),
            Some(WebViewEditAction::SelectAll)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND, "z"),
            Some(WebViewEditAction::Undo)
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND | SHIFT, "Z"),
            Some(WebViewEditAction::Redo)
        );
        assert_eq!(webview_edit_action_for_macos_flags(CONTROL, "c"), None);
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND | CONTROL, "c"),
            None
        );
        assert_eq!(
            webview_edit_action_for_macos_flags(COMMAND | SHIFT, "c"),
            None
        );
        assert_eq!(webview_edit_action_for_macos_flags(COMMAND, "t"), None);
    }
}
