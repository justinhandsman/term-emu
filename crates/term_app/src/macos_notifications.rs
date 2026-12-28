//! Native macOS `UNUserNotificationCenter` delivery and click routing.
//!
//! Replaces `osascript` (`display notification`), which attributes banners to
//! `Script Editor` and launches Script Editor on click instead of TermEmu.

#[cfg(target_os = "macos")]
mod imp {
    use block2::{Block, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{ClassType, class, define_class, msg_send};
    use objc2_foundation::{NSObject, NSString};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use term_core::{PaneId, TabId};
    use uuid::Uuid;

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    // UNAuthorizationOptionBadge (1<<0) | Sound (1<<1) | Alert (1<<2)
    const AUTH_OPTIONS: usize = (1 << 0) | (1 << 1) | (1 << 2);
    // UNNotificationPresentationOptionSound (1<<1) | List (1<<3) | Banner (1<<4)
    const PRESENT_OPTIONS: usize = (1 << 1) | (1 << 3) | (1 << 4);

    static DELEGATE_INSTALLED: AtomicBool = AtomicBool::new(false);
    static CLICKED_QUEUE: Mutex<Vec<(Option<TabId>, Option<PaneId>)>> = Mutex::new(Vec::new());
    static WAKE_CB: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);

    fn has_bundle_identifier() -> bool {
        unsafe {
            let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
            if bundle.is_null() {
                return false;
            }
            let ident: *mut AnyObject = msg_send![bundle, bundleIdentifier];
            !ident.is_null()
        }
    }

    unsafe fn nsstring_to_rust(obj: *mut AnyObject) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let s: &NSString = unsafe { &*(obj as *const NSString) };
        Some(s.to_string())
    }

    fn activate_termemu_app() {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            if app.is_null() {
                return;
            }
            let _: () = msg_send![app, activateIgnoringOtherApps: Bool::YES];
            let windows: *mut AnyObject = msg_send![app, windows];
            if !windows.is_null() {
                let count: usize = msg_send![windows, count];
                for i in 0..count {
                    let win: *mut AnyObject = msg_send![windows, objectAtIndex: i];
                    if !win.is_null() {
                        let is_mini: Bool = msg_send![win, isMiniaturized];
                        if is_mini.as_bool() {
                            let _: () = msg_send![win, deminiaturize: std::ptr::null_mut::<AnyObject>()];
                        }
                        let _: () = msg_send![win, makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()];
                        break;
                    }
                }
            }
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "TermEmuNotificationDelegate"]
        #[ivars = ()]
        struct TermEmuNotificationDelegate;

        impl TermEmuNotificationDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: *mut AnyObject,
                _notification: *mut AnyObject,
                completion_handler: *const Block<dyn Fn(usize)>,
            ) {
                if !completion_handler.is_null() {
                    unsafe { (*completion_handler).call((PRESENT_OPTIONS,)) };
                }
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive_response(
                &self,
                _center: *mut AnyObject,
                response: *mut AnyObject,
                completion_handler: *const Block<dyn Fn()>,
            ) {
                let mut tab_id: Option<TabId> = None;
                let mut pane_id: Option<PaneId> = None;

                if !response.is_null() {
                    unsafe {
                        let notif: *mut AnyObject = msg_send![response, notification];
                        if !notif.is_null() {
                            let req: *mut AnyObject = msg_send![notif, request];
                            if !req.is_null() {
                                let content: *mut AnyObject = msg_send![req, content];
                                if !content.is_null() {
                                    let user_info: *mut AnyObject = msg_send![content, userInfo];
                                    if !user_info.is_null() {
                                        let k_tab = NSString::from_str("tab_id");
                                        let v_tab: *mut AnyObject =
                                            msg_send![user_info, objectForKey: &*k_tab];
                                        if let Some(s) = nsstring_to_rust(v_tab)
                                            && let Ok(u) = Uuid::parse_str(&s)
                                        {
                                            tab_id = Some(TabId(u));
                                        }

                                        let k_pane = NSString::from_str("pane_id");
                                        let v_pane: *mut AnyObject =
                                            msg_send![user_info, objectForKey: &*k_pane];
                                        if let Some(s) = nsstring_to_rust(v_pane)
                                            && let Ok(u) = Uuid::parse_str(&s)
                                        {
                                            pane_id = Some(PaneId(u));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                activate_termemu_app();
                if let Ok(mut q) = CLICKED_QUEUE.lock() {
                    q.push((tab_id, pane_id));
                }
                if let Ok(guard) = WAKE_CB.lock()
                    && let Some(cb) = guard.as_ref()
                {
                    cb();
                }
                if !completion_handler.is_null() {
                    unsafe { (*completion_handler).call(()) };
                }
            }
        }
    );

    fn ensure_delegate_installed() -> bool {
        if !has_bundle_identifier() {
            return false;
        }
        if DELEGATE_INSTALLED.swap(true, Ordering::SeqCst) {
            return true;
        }
        unsafe {
            let center: *mut AnyObject =
                msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
            if center.is_null() {
                DELEGATE_INSTALLED.store(false, Ordering::SeqCst);
                return false;
            }
            let delegate: Retained<TermEmuNotificationDelegate> =
                msg_send![TermEmuNotificationDelegate::class(), new];
            let delegate_ptr: *mut AnyObject = Retained::as_ptr(&delegate) as *mut AnyObject;
            let _: () = msg_send![center, setDelegate: delegate_ptr];
            // `UNUserNotificationCenter.delegate` is weak; keep the singleton alive for app lifetime.
            std::mem::forget(delegate);
        }
        true
    }

    pub fn set_click_wake_callback(cb: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut guard) = WAKE_CB.lock() {
            *guard = Some(Box::new(cb));
        }
        let _ = ensure_delegate_installed();
    }

    pub fn drain_clicked_notifications() -> Vec<(Option<TabId>, Option<PaneId>)> {
        if let Ok(mut q) = CLICKED_QUEUE.lock() {
            std::mem::take(&mut *q)
        } else {
            Vec::new()
        }
    }

    fn post_request(
        title: &str,
        subtitle: &str,
        body: &str,
        tab_id: Option<TabId>,
        pane_id: Option<PaneId>,
    ) {
        unsafe {
            let center: *mut AnyObject =
                msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
            if center.is_null() {
                return;
            }
            let content: *mut AnyObject = msg_send![class!(UNMutableNotificationContent), new];
            if content.is_null() {
                return;
            }

            let ns_title = NSString::from_str(title);
            let _: () = msg_send![content, setTitle: &*ns_title];

            if !subtitle.trim().is_empty() {
                let ns_sub = NSString::from_str(subtitle);
                let _: () = msg_send![content, setSubtitle: &*ns_sub];
            }

            let safe_body = if body.trim().is_empty() { title } else { body };
            let ns_body = NSString::from_str(safe_body);
            let _: () = msg_send![content, setBody: &*ns_body];

            // Attach tab/pane routing metadata so clicking opens the exact thread.
            let dict: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
            if !dict.is_null() {
                if let Some(tid) = tab_id {
                    let k = NSString::from_str("tab_id");
                    let v = NSString::from_str(&tid.0.to_string());
                    let _: () = msg_send![dict, setObject: &*v, forKey: &*k];
                }
                if let Some(pid) = pane_id {
                    let k = NSString::from_str("pane_id");
                    let v = NSString::from_str(&pid.0.to_string());
                    let _: () = msg_send![dict, setObject: &*v, forKey: &*k];
                }
                let _: () = msg_send![content, setUserInfo: dict];
            }

            let req_id = NSString::from_str(&format!("termemu-{}", Uuid::new_v4()));
            let req: *mut AnyObject = msg_send![
                class!(UNNotificationRequest),
                requestWithIdentifier: &*req_id,
                content: content,
                trigger: std::ptr::null_mut::<AnyObject>()
            ];
            if req.is_null() {
                return;
            }

            let done = RcBlock::new(|_err: *mut AnyObject| {});
            let _: () = msg_send![center, addNotificationRequest: req, withCompletionHandler: &*done];
        }
    }

    pub fn deliver_macos_notification(
        title: String,
        subtitle: String,
        body: String,
        tab_id: Option<TabId>,
        pane_id: Option<PaneId>,
    ) {
        if !ensure_delegate_installed() {
            // Unbundled binary (e.g. `cargo run`): never fall back to osascript/Script Editor.
            return;
        }
        unsafe {
            let center: *mut AnyObject =
                msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
            if center.is_null() {
                return;
            }
            let block = RcBlock::new(move |granted: Bool, _err: *mut AnyObject| {
                if granted.as_bool() {
                    post_request(&title, &subtitle, &body, tab_id, pane_id);
                }
            });
            let _: () = msg_send![
                center,
                requestAuthorizationWithOptions: AUTH_OPTIONS,
                completionHandler: &*block
            ];
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use term_core::{PaneId, TabId};

    pub fn set_click_wake_callback(_cb: impl Fn() + Send + Sync + 'static) {}
    pub fn drain_clicked_notifications() -> Vec<(Option<TabId>, Option<PaneId>)> {
        Vec::new()
    }
    pub fn deliver_macos_notification(
        _title: String,
        _subtitle: String,
        _body: String,
        _tab_id: Option<TabId>,
        _pane_id: Option<PaneId>,
    ) {
    }
}

pub use imp::{
    deliver_macos_notification, drain_clicked_notifications, set_click_wake_callback,
};
