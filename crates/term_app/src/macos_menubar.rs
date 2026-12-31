//! Native macOS top-bar menu (`NSStatusItem`) showing live TermEmu session daemon
//! status and quick actions (Show TermEmu, New Tab, Settings, Start/Stop Daemon,
//! LaunchAgent toggle, Quit).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarAction {
    ShowWindow,
    NewTab,
    OpenSettings,
    StartDaemon,
    StopDaemon,
    InstallLaunchAgent,
    RemoveLaunchAgent,
    RefreshStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuBarStatus {
    pub daemon_running: bool,
    pub daemon_summary: String,
    pub launch_agent_installed: bool,
    pub active_agents: usize,
}

impl Default for MenuBarStatus {
    fn default() -> Self {
        Self {
            daemon_running: false,
            daemon_summary: "Stopped".to_string(),
            launch_agent_installed: false,
            active_agents: 0,
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{MenuBarAction, MenuBarStatus};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{ClassType, class, define_class, msg_send, sel};
    use objc2_foundation::{NSObject, NSString};
    use std::cell::RefCell;
    use std::sync::Mutex;
    use term_core::CURRENT_VERSION;

    // NSVariableStatusItemLength = -1.0
    const NS_VARIABLE_STATUS_ITEM_LENGTH: f64 = -1.0;

    static ACTION_QUEUE: Mutex<Vec<MenuBarAction>> = Mutex::new(Vec::new());
    static WAKE_CB: Mutex<Option<Box<dyn Fn() + Send + Sync>>> = Mutex::new(None);
    static LATEST_STATUS: Mutex<Option<MenuBarStatus>> = Mutex::new(None);

    fn push_action(action: MenuBarAction) {
        if let Ok(mut q) = ACTION_QUEUE.lock() {
            q.push(action);
        }
        if let Ok(guard) = WAKE_CB.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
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
                            let _: () =
                                msg_send![win, deminiaturize: std::ptr::null_mut::<AnyObject>()];
                        }
                        let _: () = msg_send![
                            win,
                            makeKeyAndOrderFront: std::ptr::null_mut::<AnyObject>()
                        ];
                        break;
                    }
                }
            }
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "TermEmuMenuBarTarget"]
        #[ivars = ()]
        struct TermEmuMenuBarTarget;

        impl TermEmuMenuBarTarget {
            #[unsafe(method(menuWillOpen:))]
            fn menu_will_open(&self, _menu: *mut AnyObject) {
                push_action(MenuBarAction::RefreshStatus);
            }

            #[unsafe(method(onShowTermEmu:))]
            fn on_show(&self, _sender: *mut AnyObject) {
                activate_termemu_app();
                push_action(MenuBarAction::ShowWindow);
            }

            #[unsafe(method(onNewTab:))]
            fn on_new_tab(&self, _sender: *mut AnyObject) {
                activate_termemu_app();
                push_action(MenuBarAction::NewTab);
            }

            #[unsafe(method(onOpenSettings:))]
            fn on_open_settings(&self, _sender: *mut AnyObject) {
                activate_termemu_app();
                push_action(MenuBarAction::OpenSettings);
            }

            #[unsafe(method(onToggleDaemon:))]
            fn on_toggle_daemon(&self, _sender: *mut AnyObject) {
                let running = LATEST_STATUS
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.daemon_running))
                    .unwrap_or(false);
                if running {
                    push_action(MenuBarAction::StopDaemon);
                } else {
                    push_action(MenuBarAction::StartDaemon);
                }
            }

            #[unsafe(method(onToggleLaunchAgent:))]
            fn on_toggle_launch_agent(&self, _sender: *mut AnyObject) {
                let installed = LATEST_STATUS
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.launch_agent_installed))
                    .unwrap_or(false);
                if installed {
                    push_action(MenuBarAction::RemoveLaunchAgent);
                } else {
                    push_action(MenuBarAction::InstallLaunchAgent);
                }
            }

            #[unsafe(method(onQuitTermEmu:))]
            fn on_quit(&self, _sender: *mut AnyObject) {
                unsafe {
                    let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
                    if !app.is_null() {
                        let _: () =
                            msg_send![app, terminate: std::ptr::null_mut::<AnyObject>()];
                    }
                }
            }
        }
    );

    struct StatusBarHandle {
        status_item: Retained<AnyObject>,
        _target: Retained<TermEmuMenuBarTarget>,
        status_menu_item: Retained<AnyObject>,
        toggle_daemon_item: Retained<AnyObject>,
        toggle_agent_item: Retained<AnyObject>,
    }

    thread_local! {
        static HANDLE: RefCell<Option<StatusBarHandle>> = const { RefCell::new(None) };
    }

    unsafe fn make_menu_item(
        title: &str,
        action: Option<objc2::runtime::Sel>,
        target: *mut AnyObject,
        enabled: bool,
    ) -> Retained<AnyObject> {
        let ns_title = NSString::from_str(title);
        let ns_empty = NSString::from_str("");
        let alloc: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
        let item: *mut AnyObject = match action {
            Some(sel_action) => msg_send![
                alloc,
                initWithTitle: &*ns_title,
                action: sel_action,
                keyEquivalent: &*ns_empty
            ],
            None => msg_send![
                alloc,
                initWithTitle: &*ns_title,
                action: std::ptr::null::<std::ffi::c_void>(),
                keyEquivalent: &*ns_empty
            ],
        };
        if !target.is_null() {
            let _: () = msg_send![item, setTarget: target];
        }
        let _: () = msg_send![item, setEnabled: Bool::new(enabled)];
        unsafe { Retained::from_raw(item).expect("NSMenuItem init returned nil") }
    }

    fn install_on_main_thread() {
        HANDLE.with(|slot| {
            if slot.borrow().is_some() {
                return;
            }
            unsafe {
                let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
                if bar.is_null() {
                    return;
                }
                let raw_item: *mut AnyObject =
                    msg_send![bar, statusItemWithLength: NS_VARIABLE_STATUS_ITEM_LENGTH];
                if raw_item.is_null() {
                    return;
                }
                let Some(status_item) = Retained::retain(raw_item) else {
                    return;
                };

                // Configure crisp template SF Symbol icon (`terminal.fill`) on the status bar button.
                let button: *mut AnyObject = msg_send![&*status_item, button];
                if !button.is_null() {
                    let sym_name = NSString::from_str("terminal.fill");
                    let desc = NSString::from_str("TermEmu");
                    let img: *mut AnyObject = msg_send![
                        class!(NSImage),
                        imageWithSystemSymbolName: &*sym_name,
                        accessibilityDescription: &*desc
                    ];
                    if !img.is_null() {
                        let _: () = msg_send![img, setTemplate: Bool::YES];
                        let _: () = msg_send![button, setImage: img];
                    } else {
                        let fallback = NSString::from_str(">_");
                        let _: () = msg_send![button, setTitle: &*fallback];
                    }
                    let tip = NSString::from_str("TermEmu Session Daemon");
                    let _: () = msg_send![button, setToolTip: &*tip];
                }

                // Target & menu delegate
                let target_raw: *mut TermEmuMenuBarTarget =
                    msg_send![TermEmuMenuBarTarget::class(), new];
                let Some(target) = Retained::from_raw(target_raw) else {
                    return;
                };
                let target_ptr: *mut AnyObject =
                    (&*target as *const TermEmuMenuBarTarget).cast_mut().cast();

                let menu_alloc: *mut AnyObject = msg_send![class!(NSMenu), alloc];
                let menu_title = NSString::from_str("TermEmu");
                let menu_raw: *mut AnyObject = msg_send![menu_alloc, initWithTitle: &*menu_title];
                let Some(menu) = Retained::from_raw(menu_raw) else {
                    return;
                };
                let _: () = msg_send![&*menu, setAutoenablesItems: Bool::NO];
                let _: () = msg_send![&*menu, setDelegate: target_ptr];

                let header_item = make_menu_item(
                    &format!("TermEmu · v{CURRENT_VERSION}"),
                    None,
                    std::ptr::null_mut(),
                    false,
                );
                let status_menu_item = make_menu_item(
                    "○ Daemon: Checking…",
                    None,
                    std::ptr::null_mut(),
                    false,
                );
                let sep1: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
                let show_item = make_menu_item(
                    "Show TermEmu",
                    Some(sel!(onShowTermEmu:)),
                    target_ptr,
                    true,
                );
                let new_tab_item = make_menu_item(
                    "New Terminal Tab",
                    Some(sel!(onNewTab:)),
                    target_ptr,
                    true,
                );
                let settings_item = make_menu_item(
                    "Session Daemon Settings…",
                    Some(sel!(onOpenSettings:)),
                    target_ptr,
                    true,
                );
                let sep2: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
                let toggle_daemon_item = make_menu_item(
                    "Start Session Daemon",
                    Some(sel!(onToggleDaemon:)),
                    target_ptr,
                    true,
                );
                let toggle_agent_item = make_menu_item(
                    "Install Login LaunchAgent",
                    Some(sel!(onToggleLaunchAgent:)),
                    target_ptr,
                    true,
                );
                let sep3: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
                let quit_item = make_menu_item(
                    "Quit TermEmu",
                    Some(sel!(onQuitTermEmu:)),
                    target_ptr,
                    true,
                );

                let _: () = msg_send![&*menu, addItem: &*header_item];
                let _: () = msg_send![&*menu, addItem: &*status_menu_item];
                let _: () = msg_send![&*menu, addItem: sep1];
                let _: () = msg_send![&*menu, addItem: &*show_item];
                let _: () = msg_send![&*menu, addItem: &*new_tab_item];
                let _: () = msg_send![&*menu, addItem: &*settings_item];
                let _: () = msg_send![&*menu, addItem: sep2];
                let _: () = msg_send![&*menu, addItem: &*toggle_daemon_item];
                let _: () = msg_send![&*menu, addItem: &*toggle_agent_item];
                let _: () = msg_send![&*menu, addItem: sep3];
                let _: () = msg_send![&*menu, addItem: &*quit_item];

                let _: () = msg_send![&*status_item, setMenu: &*menu];

                *slot.borrow_mut() = Some(StatusBarHandle {
                    status_item,
                    _target: target,
                    status_menu_item,
                    toggle_daemon_item,
                    toggle_agent_item,
                });
            }
        });

        if let Ok(guard) = LATEST_STATUS.lock()
            && let Some(st) = guard.as_ref()
        {
            apply_status_on_main_thread(st);
        }
    }

    fn remove_on_main_thread() {
        HANDLE.with(|slot| {
            if let Some(handle) = slot.borrow_mut().take() {
                unsafe {
                    let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
                    if !bar.is_null() {
                        let _: () = msg_send![bar, removeStatusItem: &*handle.status_item];
                    }
                }
            }
        });
    }

    fn apply_status_on_main_thread(status: &MenuBarStatus) {
        HANDLE.with(|slot| {
            let borrow = slot.borrow();
            let Some(handle) = borrow.as_ref() else {
                return;
            };
            unsafe {
                let status_line = if status.daemon_running {
                    format!("● Daemon: {}", status.daemon_summary)
                } else {
                    format!("○ Daemon: {}", status.daemon_summary)
                };
                let ns_status = NSString::from_str(&status_line);
                let _: () = msg_send![&*handle.status_menu_item, setTitle: &*ns_status];

                let daemon_btn_label = if status.daemon_running {
                    "Stop Session Daemon"
                } else {
                    "Start Session Daemon"
                };
                let ns_daemon_btn = NSString::from_str(daemon_btn_label);
                let _: () = msg_send![&*handle.toggle_daemon_item, setTitle: &*ns_daemon_btn];

                let agent_btn_label = if status.launch_agent_installed {
                    "Remove Login LaunchAgent"
                } else {
                    "Install Login LaunchAgent"
                };
                let ns_agent_btn = NSString::from_str(agent_btn_label);
                let _: () = msg_send![&*handle.toggle_agent_item, setTitle: &*ns_agent_btn];

                // Update top-bar button title & tooltip cleanly (show active agent count if working).
                let button: *mut AnyObject = msg_send![&*handle.status_item, button];
                if !button.is_null() {
                    let badge = if status.active_agents > 0 {
                        format!(" {}", status.active_agents)
                    } else {
                        String::new()
                    };
                    let ns_badge = NSString::from_str(&badge);
                    let _: () = msg_send![button, setTitle: &*ns_badge];

                    let tip_str = format!("TermEmu — {status_line}");
                    let ns_tip = NSString::from_str(&tip_str);
                    let _: () = msg_send![button, setToolTip: &*ns_tip];
                }
            }
        });
    }

    pub fn set_wake_callback(cb: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut guard) = WAKE_CB.lock() {
            *guard = Some(Box::new(cb));
        }
    }

    pub fn drain_actions() -> Vec<MenuBarAction> {
        ACTION_QUEUE
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub fn set_visible(visible: bool) {
        if visible {
            install_on_main_thread();
        } else {
            remove_on_main_thread();
        }
    }

    pub fn update_status(status: MenuBarStatus) {
        if let Ok(mut guard) = LATEST_STATUS.lock() {
            *guard = Some(status.clone());
        }
        apply_status_on_main_thread(&status);
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{MenuBarAction, MenuBarStatus};

    pub fn set_wake_callback(_cb: impl Fn() + Send + Sync + 'static) {}
    pub fn drain_actions() -> Vec<MenuBarAction> {
        Vec::new()
    }
    pub fn set_visible(_visible: bool) {}
    pub fn update_status(_status: MenuBarStatus) {}
}

pub use imp::{drain_actions, set_visible, set_wake_callback, update_status};
