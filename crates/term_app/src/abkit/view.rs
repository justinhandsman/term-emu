#![allow(unexpected_cfgs)]

use super::{host::Host, surface::Surface};
use crate::macos_webview::{NativeWebViewState, ScreenshotResultCallback};
use gpui::{Bounds, Pixels, Window};
use objc::{class, msg_send, sel, sel_impl};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

type Reply = Result<Value, String>;
type EvalCallback = Box<dyn FnOnce(Reply)>;

struct Block {
    host: Arc<Host>,
    id: u32,
}

impl Drop for Block {
    fn drop(&mut self) {
        self.host.send(json!({"op": "close", "block": self.id}));
    }
}

enum Command {
    Navigate(Value, u64),
    Eval(Value, Option<u64>),
    Capture(PathBuf, u64),
}

enum Message {
    Opened(Result<Block, String>),
    Navigated(u64, Reply),
    Events(Reply),
    State(u64, Reply),
    Evaluated(u64, Reply),
    Captured(u64, Result<(u32, u32), String>),
}

pub(crate) struct AbView {
    surface: Surface,
    block: Option<Block>,
    tx: mpsc::Sender<Message>,
    rx: mpsc::Receiver<Message>,
    queued: RefCell<Vec<Command>>,
    eval_callbacks: RefCell<HashMap<u64, EvalCallback>>,
    screenshot_callbacks: RefCell<HashMap<u64, ScreenshotResultCallback>>,
    next_callback: Cell<u64>,
    navigation: Cell<u64>,
    next_event: u64,
    events_in_flight: bool,
    state_in_flight: bool,
    needs_state: bool,
    state: RefCell<NativeWebViewState>,
    page_error: RefCell<Option<String>>,
    closed_error: Option<String>,
}

impl AbView {
    pub(crate) fn attach(window: &Window) -> Option<Self> {
        match Self::try_attach(window) {
            Ok(view) => Some(view),
            Err(error) => {
                tracing::warn!(%error, "Could not attach ABKit view");
                None
            }
        }
    }

    fn try_attach(window: &Window) -> Result<Self, String> {
        let host = Host::shared()?;
        let surface = Surface::attach(window, Arc::clone(&host))?;
        let (tx, rx) = mpsc::channel();
        let reply_tx = tx.clone();
        let owner = Arc::clone(&host);
        host.request(
            json!({"op": "open", "profile": "emu-browser"}),
            move |reply| {
                let opened = reply.and_then(|value| {
                    let id = positive_u32(&value["block"])
                        .ok_or_else(|| "ABHost did not return a block ID".to_string())?;
                    Ok(Block { host: owner, id })
                });
                // If the tab closed before its open reply arrived, dropping this message
                // closes the block without requiring another UI polling tick.
                let _ = reply_tx.send(Message::Opened(opened));
            },
        );
        Ok(Self {
            surface,
            block: None,
            tx,
            rx,
            queued: RefCell::default(),
            eval_callbacks: RefCell::default(),
            screenshot_callbacks: RefCell::default(),
            next_callback: Cell::new(0),
            navigation: Cell::new(0),
            next_event: 0,
            events_in_flight: false,
            state_in_flight: false,
            needs_state: true,
            state: RefCell::default(),
            page_error: RefCell::default(),
            closed_error: None,
        })
    }

    pub(crate) fn set_frame(&mut self, bounds: Bounds<Pixels>, window: &Window) {
        self.surface.set_frame(bounds, window);
    }

    pub(crate) fn ensure_nonzero_frame(&mut self) {
        self.surface.ensure_nonzero_frame();
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.surface
            .set_visible(visible && self.closed_error.is_none());
    }

    pub(crate) fn load_url(&mut self, url: &str) -> bool {
        let url = url.trim();
        if self.closed_error.is_some() || !is_absolute_url(url) {
            return false;
        }
        self.navigate(json!({"op": "goto", "url": url}));
        true
    }

    pub(crate) fn go_back(&self) {
        self.navigate(json!({"op": "nav", "go": "back"}));
    }

    pub(crate) fn go_forward(&self) {
        self.navigate(json!({"op": "nav", "go": "forward"}));
    }

    pub(crate) fn reload(&self) {
        self.navigate(json!({"op": "nav", "go": "reload"}));
    }

    fn navigate(&self, op: Value) {
        if self.closed_error.is_some() {
            return;
        }
        let generation = self.navigation.get().wrapping_add(1);
        self.navigation.set(generation);
        self.page_error.borrow_mut().take();
        let mut state = self.state.borrow_mut();
        state.url = None;
        state.is_loading = true;
        state.estimated_progress = 0.0;
        drop(state);
        self.submit(Command::Navigate(op, generation));
    }

    pub(crate) fn current_state(&self) -> NativeWebViewState {
        self.state.borrow().clone()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed_error.is_some()
    }

    pub(crate) fn eval_js(&self, script: &str) {
        if self.closed_error.is_none() {
            self.submit(Command::Eval(eval_op(script, "isolated", false), None));
        }
    }

    pub(crate) fn eval_js_string(&self, script: &str, on_result: Box<dyn FnOnce(Option<String>)>) {
        self.eval_with_reply(
            || eval_op(script, "isolated", true),
            Box::new(move |reply| {
                on_result(reply.ok().and_then(|value| match value {
                    Value::String(text) => Some(text),
                    _ => None,
                }));
            }),
        );
    }

    pub(crate) fn eval_js_result(
        &self,
        script: &str,
        on_result: Box<dyn FnOnce(Result<String, String>)>,
    ) {
        self.eval_with_reply(
            || page_eval_op(script),
            Box::new(move |reply| {
                on_result(reply.map(|value| match value {
                    Value::String(text) => text,
                    other => other.to_string(),
                }));
            }),
        );
    }

    fn eval_with_reply(&self, op: impl FnOnce() -> Value, callback: EvalCallback) {
        if let Some(error) = &self.closed_error {
            callback(Err(error.clone()));
            return;
        }
        let id = self.next_callback_id();
        self.eval_callbacks.borrow_mut().insert(id, callback);
        self.submit(Command::Eval(op(), Some(id)));
    }

    pub(crate) fn take_screenshot_png(
        &self,
        out_path: PathBuf,
        on_result: ScreenshotResultCallback,
    ) {
        if let Some(error) = &self.closed_error {
            on_result(Err(error.clone()));
            return;
        }
        let id = self.next_callback_id();
        self.screenshot_callbacks.borrow_mut().insert(id, on_result);
        self.submit(Command::Capture(out_path, id));
    }

    fn next_callback_id(&self) -> u64 {
        let id = self.next_callback.get();
        self.next_callback.set(id.wrapping_add(1));
        id
    }

    fn submit(&self, command: Command) {
        if let Some(block) = &self.block {
            self.dispatch(block, command);
        } else {
            self.queued.borrow_mut().push(command);
        }
    }

    fn dispatch(&self, block: &Block, command: Command) {
        match command {
            Command::Navigate(mut op, generation) => {
                op["block"] = block.id.into();
                let tx = self.tx.clone();
                block.host.request(op, move |reply| {
                    let _ = tx.send(Message::Navigated(generation, reply));
                });
            }
            Command::Eval(mut op, id) => {
                op["block"] = block.id.into();
                if let Some(id) = id {
                    let tx = self.tx.clone();
                    block.host.request(op, move |reply| {
                        let value = reply.map(|mut result| {
                            result.get_mut("value").map_or(Value::Null, Value::take)
                        });
                        let _ = tx.send(Message::Evaluated(id, value));
                    });
                } else {
                    block.host.send(op);
                }
            }
            Command::Capture(path, id) => {
                let tx = self.tx.clone();
                let scale = self.surface.scale_factor();
                block.host.request(
                    json!({
                        "op": "capture", "block": block.id, "format": "png",
                        "scale": scale, "failUnresponsive": true
                    }),
                    move |reply| match reply {
                        Ok(value) => {
                            smol::spawn(async move {
                                let result =
                                    smol::unblock(move || save_capture(&path, &value)).await;
                                let _ = tx.send(Message::Captured(id, result));
                            })
                            .detach();
                        }
                        Err(error) => {
                            let _ = tx.send(Message::Captured(id, Err(error)));
                        }
                    },
                );
            }
        }
    }

    pub(crate) fn pump(&mut self) -> Option<String> {
        let mut error = None;
        while let Ok(message) = self.rx.try_recv() {
            match message {
                Message::Opened(Ok(block)) => {
                    self.surface.bind(block.id);
                    for command in self.queued.take() {
                        self.dispatch(&block, command);
                    }
                    self.block = Some(block);
                }
                Message::Opened(Err(message)) => {
                    error = Some(self.close_with_error(message));
                }
                Message::Navigated(generation, reply)
                    if generation == self.navigation.get() && self.closed_error.is_none() =>
                {
                    if let Err(message) = reply {
                        self.update_page_error(Some(message), &mut error);
                    } else {
                        self.needs_state = true;
                    }
                }
                Message::Navigated(_, _) => {}
                Message::Events(reply) => {
                    self.events_in_flight = false;
                    if self.closed_error.is_none() {
                        match reply.and_then(|value| self.apply_events(&value)) {
                            Ok(()) => {}
                            Err(message) => error = Some(self.close_with_error(message)),
                        }
                    }
                }
                Message::State(generation, reply) => {
                    self.state_in_flight = false;
                    if self.closed_error.is_some() {
                        continue;
                    }
                    match reply {
                        Ok(value) if generation == self.navigation.get() => {
                            self.apply_state(value, &mut error);
                        }
                        Ok(_) => self.needs_state = true,
                        Err(message) => error = Some(self.close_with_error(message)),
                    }
                }
                Message::Evaluated(id, result) => {
                    if let Some(callback) = self.eval_callbacks.get_mut().remove(&id) {
                        callback(result);
                    }
                }
                Message::Captured(id, result) => {
                    if let Some(callback) = self.screenshot_callbacks.get_mut().remove(&id) {
                        callback(result);
                    }
                }
            }
        }
        if let Some(message) = self.surface.take_error()
            && self.block.is_some()
        {
            return Some(self.close_with_error(message));
        }
        if let Some(block) = &self.block {
            if !self.events_in_flight {
                self.events_in_flight = true;
                let tx = self.tx.clone();
                block.host.request(
                    json!({"op": "events", "block": block.id, "after": self.next_event, "wait": true}),
                    move |reply| {
                        let _ = tx.send(Message::Events(reply));
                    },
                );
            }
            if self.needs_state && !self.state_in_flight {
                self.needs_state = false;
                self.state_in_flight = true;
                let generation = self.navigation.get();
                let tx = self.tx.clone();
                block
                    .host
                    .request(json!({"op": "state", "block": block.id}), move |reply| {
                        let _ = tx.send(Message::State(generation, reply));
                    });
            }
        }
        error
    }

    fn apply_events(&mut self, reply: &Value) -> Result<(), String> {
        self.next_event = reply["next"]
            .as_u64()
            .ok_or_else(|| "ABHost returned an invalid event cursor".to_string())?;
        self.needs_state |= reply["dropped"].as_u64().unwrap_or_default() > 0;
        let events = reply["events"]
            .as_array()
            .ok_or_else(|| "ABHost returned invalid events".to_string())?;
        let Some(block) = &self.block else {
            return Ok(());
        };
        for event in events {
            match event["type"].as_str() {
                Some(
                    "url" | "title" | "progress" | "history" | "committed" | "loaded" | "failed",
                ) => {
                    self.needs_state = true;
                }
                Some("cursor") => {
                    if let Some(name) = event["name"].as_str() {
                        self.surface.set_cursor(name);
                    }
                }
                // No dialog UI owns these requests. Don't leave a page waiting on one.
                Some("dialog") if event["handled"].is_null() => {
                    block
                        .host
                        .send(json!({"op": "dialog", "block": block.id, "accept": false}));
                }
                Some("chooser") if event["handled"].as_bool() == Some(false) => {
                    block
                        .host
                        .send(json!({"op": "files", "block": block.id, "paths": null}));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn apply_state(&mut self, mut reply: Value, error: &mut Option<String>) {
        let state = self.state.get_mut();
        state.url = take_nonempty_string(&mut reply, "url");
        state.title = take_nonempty_string(&mut reply, "title");
        state.is_loading = reply["loading"].as_bool().unwrap_or_default();
        state.estimated_progress = reply["progress"]
            .as_f64()
            .unwrap_or_default()
            .clamp(0.0, 1.0);
        state.can_go_back = reply["back"].as_bool().unwrap_or_default();
        state.can_go_forward = reply["forward"].as_bool().unwrap_or_default();
        self.update_page_error(take_nonempty_string(&mut reply, "error"), error);
    }

    fn update_page_error(&mut self, message: Option<String>, error: &mut Option<String>) {
        let current = self.page_error.get_mut();
        if *current != message {
            *error = message.clone();
            *current = message;
        }
        if current.is_some() {
            // Publishing the old URL after failure would clear the bridge's error.
            let state = self.state.get_mut();
            state.url = None;
            state.is_loading = false;
        }
    }

    fn close_with_error(&mut self, message: String) -> String {
        self.surface.set_visible(false);
        self.block.take();
        self.state.get_mut().url = None;
        self.state.get_mut().is_loading = false;
        self.closed_error = Some(message.clone());
        self.cancel_callbacks(&message);
        message
    }

    fn cancel_callbacks(&mut self, message: &str) {
        self.queued.get_mut().clear();
        for (_, callback) in self.eval_callbacks.get_mut().drain() {
            callback(Err(message.to_owned()));
        }
        for (_, callback) in self.screenshot_callbacks.get_mut().drain() {
            callback(Err(message.to_owned()));
        }
    }
}

impl Drop for AbView {
    fn drop(&mut self) {
        self.cancel_callbacks("ABKit browser tab closed");
    }
}

fn page_eval_op(script: &str) -> Value {
    // Browser automation commonly passes an IIFE. Give it to ABHost as a
    // function directly, so it can run without the document allowing string eval.
    let expression = script.trim().trim_end_matches(';').trim_end();
    if (expression.starts_with("(() => {") || expression.starts_with("(function("))
        && expression.ends_with(")()")
    {
        return json!({
            "op": "eval", "function": format!("() => (\n{expression}\n)"),
            "world": "page", "failUnresponsive": true
        });
    }
    eval_op(script, "page", true)
}

fn eval_op(script: &str, world: &str, return_value: bool) -> Value {
    // Indirect eval preserves the global-script completion value. The Browser's
    // own DOM scripts run in a shared isolated world so page CSP does not block them.
    let function = if return_value {
        "source => (0, eval)(source)"
    } else {
        "source => { (0, eval)(source); }"
    };
    json!({
        "op": "eval", "function": function, "args": [script],
        "world": world, "failUnresponsive": true
    })
}

fn is_absolute_url(url: &str) -> bool {
    let Some((scheme, address)) = url.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        let Some(authority) = address.strip_prefix("//") else {
            return false;
        };
        if authority
            .split(['/', '?', '#'])
            .next()
            .is_none_or(str::is_empty)
        {
            return false;
        }
    }
    let mut bytes = scheme.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        && !url.bytes().any(|b| b.is_ascii_control())
}

fn take_nonempty_string(value: &mut Value, field: &str) -> Option<String> {
    match value.get_mut(field).map(Value::take) {
        Some(Value::String(text)) if !text.is_empty() => Some(text),
        _ => None,
    }
}

fn positive_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
}

fn save_capture(path: &Path, value: &Value) -> Result<(u32, u32), String> {
    let width = positive_u32(&value["width"]);
    let height = positive_u32(&value["height"]);
    let (Some(width), Some(height), Some(encoded)) = (width, height, value["data"].as_str()) else {
        return Err("ABHost returned an invalid screenshot".to_string());
    };
    objc::rc::autoreleasepool(|| unsafe {
        // NSData reads the base64 directly from the reply while it is borrowed.
        let input: cocoa::base::id = msg_send![class!(NSData),
            dataWithBytesNoCopy: encoded.as_ptr() length: encoded.len() freeWhenDone: objc::runtime::NO
        ];
        let data: cocoa::base::id = msg_send![class!(NSData), alloc];
        let data: cocoa::base::id =
            msg_send![data, initWithBase64EncodedData: input options: 0_usize];
        if data.is_null() {
            return Err("ABHost screenshot is not valid base64".to_string());
        }
        let data: cocoa::base::id = msg_send![data, autorelease];
        let bytes: *const u8 = msg_send![data, bytes];
        let len: usize = msg_send![data, length];
        if bytes.is_null() || len < 8 {
            return Err("ABHost returned an empty screenshot".to_string());
        }
        let png = std::slice::from_raw_parts(bytes, len);
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("ABHost returned a non-PNG screenshot".to_string());
        }
        write_screenshot(path, png)?;
        Ok((width, height))
    })
}

fn write_screenshot(path: &Path, png: &[u8]) -> Result<(), String> {
    static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create screenshot dir: {error}"))?;
    }
    let temp = path.with_extension(format!(
        "tmp-{}-{}-{}.png",
        std::process::id(),
        term_core::now_unix_ms(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| format!("failed to open screenshot: {error}"))?;
    let result = file.write_all(png);
    drop(file);
    result
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|error| {
            let _ = std::fs::remove_file(&temp);
            format!("failed to save screenshot: {error}")
        })
}
