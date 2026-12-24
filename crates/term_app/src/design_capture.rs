#![allow(unexpected_cfgs)]

use gpui::{App, Window};
use term_core::DesignViewport;

pub(crate) fn capture_design(
    _window: &mut Window,
    cx: &mut App,
    html: String,
    viewport: DesignViewport,
    done: impl FnOnce(Result<String, String>) + 'static,
) {
    #[cfg(target_os = "macos")]
    let render = macos::render(_window, html, viewport.dimensions());
    cx.foreground_executor()
        .spawn(async move {
            #[cfg(target_os = "macos")]
            let result = smol::future::race(render, async {
                smol::Timer::after(std::time::Duration::from_secs(10)).await;
                Err("Timed out rendering the design capture".to_string())
            })
            .await;
            #[cfg(not(target_os = "macos"))]
            let result = {
                let _ = (html, viewport);
                Err("Design capture requires macOS WebKit".to_string())
            };
            done(result);
        })
        .detach();
}

#[cfg(target_os = "macos")]
mod macos {
    use crate::macos_webview::{OwnedNsObject, ns_string_to_rust, studio_navigation_class};
    use block::ConcreteBlock;
    use cocoa::base::{id, nil};
    use cocoa::foundation::{NSPoint, NSRect, NSSize};
    use objc::declare::ClassDecl;
    use objc::runtime::{Class, NO, Object, Sel, YES};
    use objc::{msg_send, sel, sel_impl};
    use smol::channel::{Sender, bounded};
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::LazyLock;

    type NavigationSender = Sender<Result<(), String>>;
    const NAVIGATION_SENDER: &str = "navigationSender";

    pub(super) fn render(
        window: &gpui::Window,
        html: String,
        dimensions: (u32, u32),
    ) -> impl Future<Output = Result<String, String>> + 'static {
        let (load_tx, load_rx) = bounded(1);
        // Attach synchronously while the window handle is valid.
        let view = CaptureView::new(window, dimensions, load_tx);
        async move {
            let view = view?;
            // WebKit snapshots can omit a composited srcdoc subframe. Load
            // the offline document directly in this dedicated, script-disabled
            // view with no message handler and a navigation allowlist.
            view.load(&term_core::designs::offline_preview_html(&html))?;
            load_rx
                .recv()
                .await
                .map_err(|_| "Design capture lost its navigation callback".to_string())??;
            view.wait_for_paint().await?;

            let (snapshot_tx, snapshot_rx) = bounded(1);
            view.snapshot(dimensions, snapshot_tx)?;
            smol::future::race(
                async {
                    snapshot_rx
                        .recv()
                        .await
                        .map_err(|_| "Design capture lost its snapshot callback".to_string())?
                },
                async {
                    load_rx
                        .recv()
                        .await
                        .map_err(|_| "Design capture lost its navigation callback".to_string())??;
                    Err("Design capture navigated before the snapshot was ready".to_string())
                },
            )
            .await
        }
    }

    struct CaptureView {
        view: OwnedNsObject,
        delegate: OwnedNsObject,
        _navigation: Box<NavigationSender>,
    }

    impl CaptureView {
        fn new(
            window: &gpui::Window,
            dimensions: (u32, u32),
            navigation: NavigationSender,
        ) -> Result<Self, String> {
            let parent = crate::macos_webview::extract_parent_ns_view(window)
                .ok_or_else(|| "Studio window is unavailable".to_string())?;
            unsafe {
                let config_class = class("WKWebViewConfiguration")?;
                let store_class = class("WKWebsiteDataStore")?;
                let webview_class = class("WKWebView")?;
                let config: id = msg_send![config_class, new];
                let config = owned(config, "WebKit configuration")?;
                let store: id = msg_send![store_class, nonPersistentDataStore];
                let _: () = msg_send![config.0, setWebsiteDataStore: store];
                let prefs: id = msg_send![config.0, defaultWebpagePreferences];
                let _: () = msg_send![prefs, setAllowsContentJavaScript: NO];

                let (width, height) = dimensions;
                let mut rect = rect(f64::from(width), f64::from(height));
                rect.origin.x = -f64::from(width) - 1.0;
                let view: id = msg_send![webview_class, alloc];
                let view: id = msg_send![view, initWithFrame: rect configuration: config.0];
                let view = owned(view, "capture web view")?;

                let delegate: id = msg_send![navigation_class(), new];
                let delegate = owned(delegate, "capture navigation delegate")?;
                let navigation = Box::new(navigation);
                (*delegate.0).set_ivar(
                    NAVIGATION_SENDER,
                    (&*navigation as *const NavigationSender) as usize,
                );
                let _: () = msg_send![view.0, setNavigationDelegate: delegate.0];
                // Keep the frame outside the visible bounds of the app window.
                let _: () = msg_send![parent, addSubview: view.0];
                Ok(Self {
                    view,
                    delegate,
                    _navigation: navigation,
                })
            }
        }

        fn load(&self, document: &str) -> Result<(), String> {
            unsafe {
                let document = OwnedNsObject::from_str(document)
                    .ok_or_else(|| "Could not allocate the design capture document".to_string())?;
                let navigation: id =
                    msg_send![self.view.0, loadHTMLString: document.0 baseURL: nil];
                if navigation.is_null() {
                    return Err("WebKit could not start loading the design".to_string());
                }
            }
            Ok(())
        }

        async fn wait_for_paint(&self) -> Result<(), String> {
            let (tx, rx) = bounded(1);
            // Wait in an isolated WebKit content world without enabling page scripts.
            unsafe {
                let script = OwnedNsObject::from_str(
                    "await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))); return true;"
                ).ok_or_else(|| "Could not prepare capture".to_string())?;
                let world: id = msg_send![class("WKContentWorld")?, defaultClientWorld];
                let reply = ConcreteBlock::new(move |_: id, error: id| {
                    let result = if error.is_null() {
                        Ok(())
                    } else {
                        Err(error_message(error, "WebKit could not prepare the frame"))
                    };
                    let _ = tx.try_send(result);
                })
                .copy();
                let _: () = msg_send![self.view.0, callAsyncJavaScript: script.0
                    arguments: nil inFrame: nil inContentWorld: world completionHandler: &*reply];
            }
            rx.recv()
                .await
                .map_err(|_| "Lost WebKit frame callback".to_string())?
        }

        fn snapshot(
            &self,
            dimensions: (u32, u32),
            tx: Sender<Result<String, String>>,
        ) -> Result<(), String> {
            unsafe {
                let config_class = class("WKSnapshotConfiguration")?;
                let config: id = msg_send![config_class, new];
                let config = owned(config, "WebKit snapshot configuration")?;
                let bounds: NSRect = msg_send![self.view.0, bounds];
                let _: () = msg_send![config.0, setRect: bounds];
                let _: () = msg_send![config.0, setAfterScreenUpdates: YES];
                let reply = ConcreteBlock::new(move |image: id, error: id| {
                    if tx.is_closed() {
                        return;
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if error.is_null() {
                            png_base64(image, dimensions)
                        } else {
                            Err(error_message(
                                error,
                                "WebKit could not take the design snapshot",
                            ))
                        }
                    }))
                    .unwrap_or_else(|_| Err("Could not encode the design snapshot".to_string()));
                    let _ = tx.try_send(result);
                })
                .copy();
                let _: () = msg_send![self.view.0, takeSnapshotWithConfiguration: config.0
                    completionHandler: &*reply];
            }
            Ok(())
        }
    }

    impl Drop for CaptureView {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![self.view.0, setNavigationDelegate: nil];
                (*self.delegate.0).set_ivar(NAVIGATION_SENDER, 0_usize);
                let _: () = msg_send![self.view.0, stopLoading];
                let _: () = msg_send![self.view.0, removeFromSuperview];
            }
        }
    }

    fn navigation_class() -> &'static Class {
        static CLASS: LazyLock<&'static Class> = LazyLock::new(|| {
            let mut decl =
                ClassDecl::new("TermEmuDesignCaptureNavigation", studio_navigation_class())
                    .expect("register design capture navigation delegate");
            decl.add_ivar::<usize>(NAVIGATION_SENDER);
            unsafe {
                decl.add_method(
                    sel!(webView:didFinishNavigation:),
                    did_finish as extern "C" fn(&Object, Sel, id, id),
                );
                for selector in [
                    sel!(webView:didFailProvisionalNavigation:withError:),
                    sel!(webView:didFailNavigation:withError:),
                ] {
                    decl.add_method(
                        selector,
                        did_fail as extern "C" fn(&Object, Sel, id, id, id),
                    );
                }
                decl.add_method(
                    sel!(webViewWebContentProcessDidTerminate:),
                    did_terminate as extern "C" fn(&Object, Sel, id),
                );
            }
            decl.register()
        });
        *CLASS
    }

    fn signal(delegate: &Object, result: Result<(), String>) {
        unsafe {
            let sender = *delegate.get_ivar::<usize>(NAVIGATION_SENDER) as *const NavigationSender;
            if let Some(sender) = sender.as_ref() {
                let _ = sender.try_send(result);
            }
        }
    }

    extern "C" fn did_finish(delegate: &Object, _: Sel, _: id, _: id) {
        signal(delegate, Ok(()));
    }

    extern "C" fn did_fail(delegate: &Object, _: Sel, _: id, _: id, error: id) {
        signal(
            delegate,
            Err(error_message(error, "WebKit could not load the design")),
        );
    }

    extern "C" fn did_terminate(delegate: &Object, _: Sel, _: id) {
        signal(
            delegate,
            Err("The design capture web process exited".to_string()),
        );
    }

    fn error_message(error: id, fallback: &str) -> String {
        unsafe {
            let desc: id = msg_send![error, localizedDescription];
            ns_string_to_rust(desc).unwrap_or_else(|| fallback.to_string())
        }
    }

    fn class(name: &str) -> Result<&'static Class, String> {
        Class::get(name).ok_or_else(|| format!("{name} is unavailable"))
    }

    fn owned(object: id, name: &str) -> Result<OwnedNsObject, String> {
        if object.is_null() {
            Err(format!("Could not create the {name}"))
        } else {
            Ok(OwnedNsObject(object))
        }
    }

    fn rect(width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height))
    }

    fn png_base64(image: id, dimensions: (u32, u32)) -> Result<String, String> {
        if image.is_null() {
            return Err("WebKit returned an empty design snapshot".to_string());
        }
        unsafe {
            let cg_image: *const c_void = msg_send![image,
                CGImageForProposedRect: ptr::null_mut::<NSRect>() context: nil hints: nil];
            if cg_image.is_null() {
                return Err("The design snapshot has no bitmap".to_string());
            }
            let rep_class = class("NSBitmapImageRep")?;
            let rep: id = msg_send![rep_class, alloc];
            let rep: id = msg_send![rep, initWithCGImage: cg_image];
            let rep = owned(rep, "design snapshot bitmap")?;
            let (width, height) = (dimensions.0 as isize, dimensions.1 as isize);
            let rep_width: isize = msg_send![rep.0, pixelsWide];
            let rep_height: isize = msg_send![rep.0, pixelsHigh];
            // AppKit can return backing pixels (e.g. 2×) for a point-sized WebKit viewport.
            let rep = if (rep_width, rep_height) != (width, height) {
                resize_bitmap(cg_image, width, height)?
            } else {
                rep
            };
            let dictionary = class("NSDictionary")?;
            let properties: id = msg_send![dictionary, dictionary];
            let png: id = msg_send![rep.0, representationUsingType: 4_usize properties: properties];
            let encoded: id = msg_send![png, base64EncodedStringWithOptions: 0_usize];
            ns_string_to_rust(encoded).ok_or_else(|| "Could not encode the design PNG".to_string())
        }
    }

    fn bitmap(width: isize, height: isize) -> Result<OwnedNsObject, String> {
        let color_space = unsafe { OwnedNsObject::from_str("NSDeviceRGBColorSpace") }
            .ok_or_else(|| "Could not create the PNG color space".to_string())?;
        let rep_class = class("NSBitmapImageRep")?;
        unsafe {
            let output: id = msg_send![rep_class, alloc];
            let output: id = msg_send![output, initWithBitmapDataPlanes: ptr::null_mut::<*mut u8>()
                pixelsWide: width pixelsHigh: height bitsPerSample: 8_isize samplesPerPixel: 4_isize
                hasAlpha: YES isPlanar: NO colorSpaceName: color_space.0 bytesPerRow: 0_isize bitsPerPixel: 0_isize];
            owned(output, "design PNG bitmap")
        }
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGContextDrawImage(context: *mut c_void, rect: NSRect, image: *const c_void);
    }

    fn resize_bitmap(
        source: *const c_void,
        width: isize,
        height: isize,
    ) -> Result<OwnedNsObject, String> {
        let output = bitmap(width, height)?;
        let graphics_class = class("NSGraphicsContext")?;
        unsafe {
            let graphics: id =
                msg_send![graphics_class, graphicsContextWithBitmapImageRep: output.0];
            if graphics.is_null() {
                return Err("Could not resize the design snapshot".to_string());
            }
            let context: *mut c_void = msg_send![graphics, CGContext];
            if context.is_null() {
                return Err("Could not access the design bitmap context".to_string());
            }
            CGContextDrawImage(context, rect(width as f64, height as f64), source);
        }
        Ok(output)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn capture_png_uses_viewport_pixels_on_retina() {
            unsafe {
                let pool: id = msg_send![class("NSAutoreleasePool").unwrap(), new];
                let _pool = OwnedNsObject(pool);
                let rep = bitmap(8, 6).unwrap();
                let red: id = msg_send![class("NSColor").unwrap(),
                    colorWithDeviceRed: 1.0_f64 green: 0.0_f64 blue: 0.0_f64 alpha: 1.0_f64];
                for y in 0..6_isize {
                    for x in 0..8_isize {
                        let _: () = msg_send![rep.0, setColor: red atX: x y: y];
                    }
                }
                let image: id = msg_send![class("NSImage").unwrap(), alloc];
                let image: id = msg_send![image, initWithSize: NSSize::new(4.0, 3.0)];
                let image = OwnedNsObject(image);
                let _: () = msg_send![image.0, addRepresentation: rep.0];

                let png = png_base64(image.0, (4, 3)).unwrap();
                let png = OwnedNsObject::from_str(&png).unwrap();
                let data: id = msg_send![class("NSData").unwrap(), alloc];
                let data: id = msg_send![data, initWithBase64EncodedString: png.0 options: 0_usize];
                let data = owned(data, "decoded snapshot PNG").unwrap();
                let bytes: *const u8 = msg_send![data.0, bytes];
                let len: usize = msg_send![data.0, length];
                assert!(len >= 24 && !bytes.is_null());
                let bytes = std::slice::from_raw_parts(bytes, len);
                assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
                assert_eq!(&bytes[16..24], &[0, 0, 0, 4, 0, 0, 0, 3]);
                let decoded: id =
                    msg_send![class("NSBitmapImageRep").unwrap(), imageRepWithData: data.0];
                let pixel: id = msg_send![decoded, colorAtX: 0_isize y: 0_isize];
                let red: f64 = msg_send![pixel, redComponent];
                let green: f64 = msg_send![pixel, greenComponent];
                let alpha: f64 = msg_send![pixel, alphaComponent];
                assert!(
                    red > 0.9 && green < 0.1 && alpha > 0.9,
                    "red={red}, green={green}, alpha={alpha}"
                );
            }
        }
    }
}
