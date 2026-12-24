use super::host::Host;
use gpui::{Bounds, Pixels, Window};
use std::sync::Arc;

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use serde_json::json;
    use std::{
        ffi::{CStr, c_char, c_void},
        ptr::NonNull,
        sync::mpsc,
    };

    #[repr(C)]
    struct NativeEvent {
        kind: u32,
        detail: u32,
        flags: u32,
        button: u32,
        clicks: u32,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        key: *const u8,
        key_len: usize,
        code: *const c_char,
    }

    unsafe extern "C" {
        fn emu_abkit_service(error: *mut i32) -> *const c_char;
        fn emu_abkit_surface_attach(
            parent: *mut c_void,
            pid: u32,
            context: *const c_void,
            emit: extern "C" fn(*const c_void, u32, *const NativeEvent),
            scale: *mut f64,
        ) -> *mut c_void;
        fn emu_abkit_surface_bind(view: *mut c_void, block: u32);
        fn emu_abkit_surface_frame(
            view: *mut c_void,
            parent: *mut c_void,
            x: f64,
            y: f64,
            width: f64,
            height: f64,
        ) -> f64;
        fn emu_abkit_surface_css_size(view: *mut c_void, width: u32, height: u32);
        fn emu_abkit_surface_visible(view: *mut c_void, visible: bool);
        fn emu_abkit_surface_stopping(view: *mut c_void);
        fn emu_abkit_surface_cursor(view: *mut c_void, name: *const u8, len: usize);
        fn emu_abkit_surface_detach(view: *mut c_void);
    }

    extern "C" fn emit(context: *const c_void, block: u32, event: *const NativeEvent) {
        // AppKit calls synchronously on the main thread; Surface owns the Arc until detach returns.
        let (host, event) = unsafe { (&*context.cast::<Host>(), &*event) };
        let key = || {
            // String bytes remain valid for the duration of this callback.
            let bytes = unsafe { std::slice::from_raw_parts(event.key, event.key_len) };
            std::str::from_utf8(bytes).ok()
        };
        let mods = || {
            ["shift", "ctrl", "alt", "meta"]
                .into_iter()
                .enumerate()
                .filter_map(|(bit, name)| ((event.flags & (1 << bit)) != 0).then_some(name))
                .collect::<Vec<_>>()
        };
        let step = match event.kind {
            0 => {
                let action = ["move", "down", "up"][event.detail as usize];
                let button = ["left", "right", "middle"][event.button as usize];
                json!({"type": "mouse", "action": action, "button": button,
                       "x": event.x, "y": event.y, "clicks": event.clicks, "mods": mods()})
            }
            1 => json!({"type": "wheel", "x": event.x, "y": event.y,
                        "dx": event.dx, "dy": event.dy, "mods": mods(),
                        "precise": event.detail != 0, "stop": event.detail == 2}),
            2 => {
                let Some(key) = key() else { return };
                let action = if event.detail != 0 { "down" } else { "up" };
                let code = (!event.code.is_null())
                    .then(|| unsafe { CStr::from_ptr(event.code) }.to_str().ok())
                    .flatten();
                json!({"type": "key", "action": action, "key": key, "code": code, "mods": mods()})
            }
            3 => {
                let Some(text) = key() else { return };
                json!({"type": "text", "text": text})
            }
            4 => {
                host.send(json!({"op": "focus", "block": block, "value": event.detail != 0}));
                return;
            }
            5 => {
                let Some(action) = key() else { return };
                host.send(json!({"op": "edit", "block": block, "action": action}));
                return;
            }
            _ => return,
        };
        host.send(json!({"op": "input", "block": block, "live": true, "events": [step]}));
    }

    fn parent_view(window: &Window) -> Option<*mut c_void> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr()),
            _ => None,
        }
    }

    #[derive(Copy, Clone, PartialEq)]
    struct Viewport {
        width: u32,
        height: u32,
        scale: f64,
    }

    struct Opening {
        reply: mpsc::Receiver<Result<(), String>>,
        was_hidden: bool,
    }

    pub(in crate::abkit) struct Surface {
        view: NonNull<c_void>,
        mach: &'static str,
        host: Arc<Host>,
        block: Option<u32>,
        opening: Option<Opening>,
        presenting: bool,
        viewport: Option<Viewport>,
        scale: f64,
        visible: bool,
    }

    impl Surface {
        pub(in crate::abkit) fn attach(window: &Window, host: Arc<Host>) -> Result<Self, String> {
            let parent = parent_view(window).ok_or("ABKit requires an AppKit window")?;
            let mut error = 0;
            let mach = unsafe { emu_abkit_service(&mut error) };
            if mach.is_null() {
                return Err(format!("Could not check in ABKit Mach service ({error})"));
            }
            let mach = unsafe { CStr::from_ptr(mach) }
                .to_str()
                .map_err(|error| error.to_string())?;
            let mut scale = 1.0;
            let view = unsafe {
                emu_abkit_surface_attach(
                    parent,
                    host.pid(),
                    Arc::as_ptr(&host).cast(),
                    emit,
                    &mut scale,
                )
            };
            Ok(Self {
                view: NonNull::new(view).ok_or("Could not attach ABKit surface")?,
                mach,
                host,
                block: None,
                opening: None,
                presenting: false,
                viewport: None,
                scale,
                visible: false,
            })
        }

        pub(crate) fn bind(&mut self, block: u32) {
            debug_assert!(self.block.is_none());
            unsafe { emu_abkit_surface_bind(self.view.as_ptr(), block) };
            self.block = Some(block);
            self.host
                .send(json!({"op": "focus", "block": block, "value": false}));
            if let Some(viewport) = self.viewport.take() {
                self.set_viewport(viewport);
            } else {
                self.ensure_nonzero_frame();
            }
            if self.visible {
                self.start_presenting(block);
            }
        }

        pub(crate) fn set_frame(&mut self, bounds: Bounds<Pixels>, window: &Window) {
            let Some(parent) = parent_view(window) else {
                return;
            };
            let x = f64::from(f32::from(bounds.origin.x));
            let y = f64::from(f32::from(bounds.origin.y));
            let width = f64::from(f32::from(bounds.size.width)).max(0.0);
            let height = f64::from(f32::from(bounds.size.height)).max(0.0);
            self.scale =
                unsafe { emu_abkit_surface_frame(self.view.as_ptr(), parent, x, y, width, height) };
            // GPUI can briefly lay out the pane at a collapsed size during a tab switch.
            if width >= 32.0 && height >= 32.0 {
                self.set_viewport(Viewport {
                    width: width.round().min(16384.0) as u32,
                    height: height.round().min(16384.0) as u32,
                    scale: self.scale,
                });
            }
        }

        pub(crate) fn scale_factor(&self) -> f64 {
            self.scale
        }

        pub(crate) fn ensure_nonzero_frame(&mut self) {
            self.set_viewport(Viewport {
                scale: self.scale,
                ..self.viewport.unwrap_or(Viewport {
                    width: 1280,
                    height: 800,
                    scale: self.scale,
                })
            });
        }

        fn set_viewport(&mut self, viewport: Viewport) {
            if self.viewport == Some(viewport) {
                return;
            }
            self.viewport = Some(viewport);
            unsafe {
                emu_abkit_surface_css_size(self.view.as_ptr(), viewport.width, viewport.height)
            };
            if let Some(block) = self.block {
                self.host.send(
                    json!({"op": "viewport", "block": block, "width": viewport.width,
                                      "height": viewport.height, "scale": viewport.scale}),
                );
            }
        }

        pub(crate) fn set_visible(&mut self, visible: bool) {
            if self.visible == visible {
                return;
            }
            self.visible = visible;
            unsafe { emu_abkit_surface_visible(self.view.as_ptr(), visible) };
            let Some(block) = self.block else { return };
            if visible {
                if !self.presenting && self.opening.is_none() {
                    self.start_presenting(block);
                }
            } else if self.presenting {
                self.stop_presenting(block);
            } else if let Some(opening) = &mut self.opening {
                // Let the handshake finish before stopping: a failed present produces no Mach bye.
                opening.was_hidden = true;
            }
        }

        fn start_presenting(&mut self, block: u32) {
            let (tx, reply) = mpsc::channel();
            self.opening = Some(Opening {
                reply,
                was_hidden: false,
            });
            self.host.request(
                json!({"op": "present", "block": block, "to": {"mach": self.mach}}),
                move |reply| {
                    let _ = tx.send(reply.map(|_| ()));
                },
            );
        }

        fn stop_presenting(&mut self, block: u32) {
            self.presenting = false;
            unsafe { emu_abkit_surface_stopping(self.view.as_ptr()) };
            self.host
                .send(json!({"op": "present", "block": block, "to": null}));
        }

        pub(crate) fn take_error(&mut self) -> Option<String> {
            let opening = self.opening.as_ref()?;
            let result = match opening.reply.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("ABKit presentation disconnected".into())
                }
            };
            let was_hidden = opening.was_hidden;
            self.opening = None;
            let block = self.block.expect("presentation requires a block");
            match result {
                Ok(()) => {
                    self.presenting = true;
                    if !self.visible {
                        self.stop_presenting(block);
                    }
                }
                Err(_) if !self.visible => {}
                Err(_) if was_hidden => self.start_presenting(block),
                Err(error) => return Some(format!("Could not present ABKit page: {error}")),
            }
            None
        }

        pub(crate) fn set_cursor(&mut self, name: &str) {
            unsafe { emu_abkit_surface_cursor(self.view.as_ptr(), name.as_ptr(), name.len()) };
        }
    }

    impl Drop for Surface {
        fn drop(&mut self) {
            self.set_visible(false);
            if self.opening.is_some()
                && let Some(block) = self.block
            {
                self.host
                    .send(json!({"op": "present", "block": block, "to": null}));
            }
            unsafe { emu_abkit_surface_detach(self.view.as_ptr()) };
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) use macos::Surface;

#[cfg(not(target_os = "macos"))]
pub(super) enum Surface {}

#[cfg(not(target_os = "macos"))]
impl Surface {
    pub(super) fn attach(_window: &Window, _host: Arc<Host>) -> Result<Self, String> {
        Err("ABKit embedding requires macOS".into())
    }

    pub(super) fn bind(&mut self, _block: u32) {
        match *self {}
    }

    pub(super) fn set_frame(&mut self, _bounds: Bounds<Pixels>, _window: &Window) {
        match *self {}
    }

    pub(super) fn ensure_nonzero_frame(&mut self) {
        match *self {}
    }

    pub(super) fn set_visible(&mut self, _visible: bool) {
        match *self {}
    }

    pub(super) fn set_cursor(&mut self, _name: &str) {
        match *self {}
    }

    pub(super) fn scale_factor(&self) -> f64 {
        match *self {}
    }

    pub(super) fn take_error(&mut self) -> Option<String> {
        match *self {}
    }
}
