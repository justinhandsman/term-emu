use super::{NativeWebView, OwnedNsObject, ns_string_to_rust};
use block::Block;
use cocoa::base::id;
use objc::declare::ClassDecl;
use objc::runtime::{BOOL, Class, Object, Sel, YES};
use objc::{class, msg_send, sel, sel_impl};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::LazyLock;

// CSP restricts resource loads, but a link or a meta refresh can still navigate
// the sandbox itself. Studio documents never need a network navigation.
extern "C" fn decide(_: &Object, _: Sel, _: id, action: id, handler: id) {
    unsafe {
        let request: id = msg_send![action, request];
        let url: id = msg_send![request, URL];
        let text: id = msg_send![url, absoluteString];
        let allow = matches!(
            ns_string_to_rust(text).as_deref(),
            Some("about:blank" | "about:srcdoc")
        );
        let reply = &*handler.cast::<Block<(isize,), ()>>();
        reply.call((isize::from(allow),));
    }
}

pub(crate) fn studio_navigation_class() -> &'static Class {
    static CLASS: LazyLock<&Class> = LazyLock::new(|| {
        let mut class = ClassDecl::new("TermEmuStudioNavigation", class!(NSObject)).unwrap();
        unsafe {
            class.add_method(
                sel!(webView:decidePolicyForNavigationAction:decisionHandler:),
                decide as extern "C" fn(&Object, Sel, id, id, id),
            );
        }
        class.register()
    });
    &CLASS
}

type Callback = Rc<dyn Fn(String)>;

extern "C" fn receive(this: &Object, _: Sel, _: id, message: id) {
    // WebKit exposes the channel to every frame. Only the trusted outer page
    // can forward a selection. Never unwind across the Objective-C boundary.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let frame: id = msg_send![message, frameInfo];
        let main: BOOL = msg_send![frame, isMainFrame];
        if main != YES {
            return;
        }
        let body: id = msg_send![message, body];
        let string: BOOL = msg_send![body, isKindOfClass: class!(NSString)];
        if string != YES {
            return;
        }
        let length: usize = msg_send![body, length];
        if length <= 4096
            && let Some(value) = ns_string_to_rust(body)
        {
            let callback = this.get_ivar::<*mut c_void>("callback").cast::<Callback>();
            Rc::clone(&*callback)(value);
        }
    }));
}

extern "C" fn dealloc(this: &mut Object, _: Sel) {
    unsafe {
        let callback = this.get_ivar::<*mut c_void>("callback").cast::<Callback>();
        if !callback.is_null() {
            drop(Box::from_raw(callback));
        }
        let _: () = msg_send![super(this, studio_navigation_class()), dealloc];
    }
}

fn handler_class() -> &'static Class {
    static CLASS: LazyLock<&Class> = LazyLock::new(|| {
        let mut class = ClassDecl::new("TermEmuStudioHandler", studio_navigation_class()).unwrap();
        class.add_ivar::<*mut c_void>("callback");
        unsafe {
            class.add_method(
                sel!(userContentController:didReceiveScriptMessage:),
                receive as extern "C" fn(&Object, Sel, id, id),
            );
            class.add_method(sel!(dealloc), dealloc as extern "C" fn(&mut Object, Sel));
        }
        class.register()
    });
    &CLASS
}

impl NativeWebView {
    pub(crate) fn set_studio_message_handler(&mut self, callback: Box<dyn Fn(String)>) {
        unsafe {
            let config: id = msg_send![self.webview, configuration];
            let controller: id = msg_send![config, userContentController];
            let name = OwnedNsObject::from_str("studio").unwrap();
            let handler: id = msg_send![handler_class(), new];
            let callback: Callback = Rc::from(callback);
            (*handler).set_ivar(
                "callback",
                Box::into_raw(Box::new(callback)).cast::<c_void>(),
            );
            // The content controller retains the handler for this WebView only.
            let _: () = msg_send![controller, removeScriptMessageHandlerForName: name.0];
            let _: () = msg_send![controller, addScriptMessageHandler: handler name: name.0];
            let _: () = msg_send![self.webview, setNavigationDelegate: handler];
            let _: () = msg_send![handler, release];
        }
    }
}
