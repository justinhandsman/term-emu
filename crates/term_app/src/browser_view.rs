#[cfg(target_os = "macos")]
use crate::abkit::BrowserWebView as NativeWebView;
#[cfg(not(target_os = "macos"))]
use crate::macos_webview::NativeWebView;
use crate::actions::{Copy, Cut, Paste, SelectAll};
use crate::components::{CodeBlock, Switch, SwitchSize, TextInput, TextInputEvent};
use crate::macos_webview::{
    WebViewEditAction, dispatch_webview_edit_action, focus_parent_window_view,
    is_native_webview_supported,
};
use crate::theme::{AppThemeState, bezel_theme, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::menu::Item;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tabs;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Controls as _, Scaffolding as _, Status as _,
    status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, AppContext, Axis, ClickEvent, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div, hsla, point,
    relative,
};
use crate::theme::px;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use term_core::browser::{BrowserWebViewCommand, resolve_omnibox_input};
use term_core::history::Uuid;
use term_core::{
    BrowserBlock, BrowserBookmark, BrowserControlBridge, BrowserInteractiveElement,
    BrowserSessionState, OnePasswordLoginSummary, OnePasswordStatus, PaneId,
    build_autofill_javascript, build_totp_autofill_javascript, check_op_status,
    default_bookmarks_path, extract_bookmark_folders, fetch_op_login_credentials,
    fetch_op_totp_code, filter_bookmarks, find_bookmark_by_url, host_from_url, list_op_logins,
    load_browser_bookmarks, normalize_bookmark_url, now_unix_ms, partition_and_filter_logins,
    save_browser_bookmarks, score_login_for_url,
};

type TabKey = (u64, u64);

const DOM_SNAPSHOT_JS: &str =
    "(function(){try{return document.documentElement?document.documentElement.outerHTML.slice(0,120000):'';}catch(e){return '';}})()";
const AGENT_HAZE_HIDE_JS: &str = "(function(){try{if(window.__meridianHazeTimer){clearTimeout(window.__meridianHazeTimer);window.__meridianHazeTimer=null;}var el=document.getElementById('__meridian_agent_haze');if(el){el.remove();}}catch(e){}})()";
const AGENT_HAZE_DURATION_MS: u64 = 3_000;

fn build_agent_haze_show_js(action_label: &str) -> String {
    let label_json =
        serde_json::to_string(action_label).unwrap_or_else(|_| "\"Automating…\"".to_string());
    format!(
        r#"(function(){{try{{if(window.__meridianHazeSuppressedUntil&&Date.now()<window.__meridianHazeSuppressedUntil){{return;}}var label={label_json};var host=document.getElementById('__meridian_agent_haze');if(!host){{host=document.createElement('div');host.id='__meridian_agent_haze';host.style.cssText='position:fixed;inset:0;z-index:2147483647;pointer-events:none;opacity:0;transition:opacity 200ms ease;';var root=host.attachShadow({{mode:'closed'}});root.innerHTML='<style>@keyframes mhPulse{{0%,100%{{box-shadow:inset 0 0 0 2.5px rgba(139,124,246,0.72),inset 0 0 38px rgba(129,140,248,0.28);}}50%{{box-shadow:inset 0 0 0 3px rgba(167,139,250,0.92),inset 0 0 54px rgba(139,124,246,0.40);}}}}@keyframes mhDot{{0%,100%{{opacity:1;transform:scale(1);}}50%{{opacity:0.45;transform:scale(0.82);}}}}.veil{{position:fixed;inset:0;pointer-events:none;background:radial-gradient(circle at 50% 45%,rgba(139,124,246,0.03),rgba(99,102,241,0.14));backdrop-filter:blur(1.25px) saturate(1.06);-webkit-backdrop-filter:blur(1.25px) saturate(1.06);animation:mhPulse 2.2s ease-in-out infinite;}}.pill{{position:fixed;left:50%;bottom:18px;transform:translateX(-50%);pointer-events:auto;display:flex;align-items:center;gap:8px;padding:6px 10px 6px 12px;border-radius:999px;background:rgba(18,20,28,0.82);border:1px solid rgba(167,139,250,0.42);box-shadow:0 8px 28px rgba(0,0,0,0.32),0 0 0 1px rgba(255,255,255,0.06) inset;backdrop-filter:blur(14px);-webkit-backdrop-filter:blur(14px);font-family:-apple-system,BlinkMacSystemFont,sans-serif;font-size:12px;color:#eef0f8;}}.dot{{width:7px;height:7px;border-radius:999px;background:#a78bfa;box-shadow:0 0 10px rgba(167,139,250,0.9);animation:mhDot 1.4s ease-in-out infinite;}}.lbl{{color:#c7cce0;max-width:220px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}}.btn{{margin-left:2px;padding:3px 9px;border-radius:999px;border:1px solid rgba(255,255,255,0.16);background:rgba(255,255,255,0.09);color:#ffffff;font-size:11px;font-weight:500;cursor:pointer;}}.btn:hover{{background:rgba(255,255,255,0.18);}}</style><div class="veil"></div><div class="pill"><span class="dot"></span><strong>Emu</strong><span class="lbl"></span><button class="btn" type="button">Take over</button></div>';var lblEl=root.querySelector('.lbl');var btnEl=root.querySelector('.btn');host.__setLabel=function(t){{if(lblEl)lblEl.textContent=t;}};if(btnEl){{btnEl.addEventListener('click',function(ev){{ev.stopPropagation();window.__meridianHazeSuppressedUntil=Date.now()+4000;if(window.__meridianHazeTimer){{clearTimeout(window.__meridianHazeTimer);window.__meridianHazeTimer=null;}}host.remove();}});}}(document.documentElement||document.body).appendChild(host);requestAnimationFrame(function(){{host.style.opacity='1';}});}}else{{host.style.opacity='1';}}if(host.__setLabel){{host.__setLabel(label);}}if(window.__meridianHazeTimer){{clearTimeout(window.__meridianHazeTimer);}}window.__meridianHazeTimer=setTimeout(function(){{var el=document.getElementById('__meridian_agent_haze');if(el){{el.style.opacity='0';setTimeout(function(){{if(el.style.opacity==='0')el.remove();}},320);}}}},2800);}}catch(e){{}}}})()"#
    )
}
const BOOKMARK_BAR_FILTER_KEY: &str = "__bar__";
const OP_BREW_INSTALL_CMD: &str = "brew install --cask 1password-cli";

#[derive(Debug, Clone)]
pub enum BrowserViewEvent {
    SetBookmarksBar(bool),
    Focused(PaneId),
    AskAgentWithBrowser { cwd: PathBuf, prompt: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserRenderMode {
    Web,
    Refs,
    Source,
}

impl BrowserRenderMode {
    fn key(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Refs => "refs",
            Self::Source => "source",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Web => 0,
            Self::Refs => 1,
            Self::Source => 2,
        }
    }

    fn from_index(ix: usize) -> Self {
        match ix {
            1 => Self::Refs,
            2 => Self::Source,
            _ => Self::Web,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowserSidePanel {
    None,
    Bookmarks,
    OnePassword,
}

#[derive(Debug, Clone)]
enum BrowserTabMenuAction {
    Reload(TabKey),
    Duplicate(TabKey),
    CopyUrl(String),
    Close(TabKey),
    CloseOthers(TabKey),
}

#[derive(Debug, Clone)]
enum BookmarkMenuAction {
    OpenInNewTab(String),
    Edit(Uuid),
    CopyUrl(String),
    UnpinFromBar(Uuid),
    Delete(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AutofillOutcome {
    filled_username: bool,
    filled_password: bool,
}

fn parse_autofill_outcome(raw: Option<&str>) -> AutofillOutcome {
    let Some(text) = raw else {
        return AutofillOutcome::default();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        return AutofillOutcome::default();
    };
    AutofillOutcome {
        filled_username: val
            .get("filledUsername")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        filled_password: val
            .get("filledPassword")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    }
}

fn parse_totp_outcome(raw: Option<&str>) -> bool {
    let Some(text) = raw else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|val| val.get("filledTotp").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

fn bookmark_default_title(page_title: &str, url: &str) -> String {
    let trimmed = page_title.trim();
    if !trimmed.is_empty() && trimmed != "Start" && trimmed != "about:meridian" {
        return trimmed.to_string();
    }
    host_from_url(url).unwrap_or_else(|| url.trim().to_string())
}

fn bookmark_initial(title: &str, url: &str) -> String {
    let candidate = host_from_url(url).unwrap_or_else(|| title.trim().to_string());
    candidate
        .chars()
        .find(|c| c.is_alphanumeric())
        .or_else(|| title.chars().find(|c| c.is_alphanumeric()))
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "•".to_string())
}

fn bookmark_dot_color(url: &str, title: &str) -> Hsla {
    let key = host_from_url(url).unwrap_or_else(|| title.to_ascii_lowercase());
    let mut hash: u32 = 2166136261;
    for b in key.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(16777619);
    }
    let palette_hues: [f32; 8] = [
        210.0 / 360.0, // blue
        158.0 / 360.0, // emerald
        32.0 / 360.0,  // amber
        270.0 / 360.0, // violet
        345.0 / 360.0, // rose
        188.0 / 360.0, // cyan
        18.0 / 360.0,  // coral
        130.0 / 360.0, // green
    ];
    let hue = palette_hues[(hash as usize) % palette_hues.len()];
    hsla(hue, 0.56, 0.45, 1.0)
}

#[derive(Debug, Clone)]
struct PageInputMeta {
    ref_id: usize,
    name: String,
    input_type: String,
    placeholder: String,
    value: String,
}

impl PageInputMeta {
    fn display_label(&self) -> String {
        if !self.placeholder.is_empty() {
            self.placeholder.clone()
        } else if !self.name.is_empty() {
            self.name.clone()
        } else {
            self.input_type.clone()
        }
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn is_safe_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || trimmed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

fn compact_href_label(href: &str) -> String {
    let without_scheme = href
        .strip_prefix("https://")
        .or_else(|| href.strip_prefix("http://"))
        .unwrap_or(href);
    truncate_chars(without_scheme, 44)
}

fn collect_page_inputs(blocks: &[BrowserBlock]) -> Vec<PageInputMeta> {
    blocks
        .iter()
        .filter_map(|blk| match blk {
            BrowserBlock::Input {
                ref_id,
                name,
                input_type,
                placeholder,
                value,
            } => Some(PageInputMeta {
                ref_id: *ref_id,
                name: name.clone(),
                input_type: input_type.clone(),
                placeholder: placeholder.clone(),
                value: value.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// Filters interactive page refs by a case-insensitive multi-token query across
/// ref ID, label, role, href, and current input value.
pub(crate) fn filter_interactive_refs<'a>(
    items: &'a [BrowserInteractiveElement],
    query: &str,
) -> Vec<&'a BrowserInteractiveElement> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return items.iter().collect();
    }
    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    items
        .iter()
        .filter(|item| {
            let ref_token = format!("[{}]", item.ref_id);
            let ref_num = item.ref_id.to_string();
            let label = item.label.to_ascii_lowercase();
            let role = item.role.to_ascii_lowercase();
            let href = item
                .href
                .as_deref()
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            let value = item.value.to_ascii_lowercase();
            tokens.iter().all(|tok| {
                ref_token.contains(tok.as_str())
                    || ref_num == *tok
                    || label.contains(tok.as_str())
                    || role.contains(tok.as_str())
                    || href.contains(tok.as_str())
                    || value.contains(tok.as_str())
            })
        })
        .collect()
}

fn tab_index_for_shortcut_digit(digit: u32, tab_count: usize) -> Option<usize> {
    if tab_count == 0 || !(1..=9).contains(&digit) {
        return None;
    }
    if digit == 9 {
        Some(tab_count - 1)
    } else {
        let idx = (digit - 1) as usize;
        (idx < tab_count).then_some(idx)
    }
}

/// Meridian browser pane backed by WKWebView or ABKit on macOS (with pure-Rust
/// fallback on non-macOS) and a shared `BrowserControlBridge` so Coding Agents can inspect
/// state, navigate, click refs, and submit form inputs live.
pub struct BrowserView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    bridge: Arc<BrowserControlBridge>,
    snapshot: BrowserSessionState,
    url_input: Entity<TextInput>,
    form_input: Entity<TextInput>,
    refs_filter_input: Entity<TextInput>,
    refs_filter_query: String,
    active_form_ref: Option<usize>,
    mode: BrowserRenderMode,
    side_panel: BrowserSidePanel,
    // Bookmarks
    bookmarks: Vec<BrowserBookmark>,
    bookmarks_mutated: bool,
    bookmark_search_input: Entity<TextInput>,
    bookmark_search_query: String,
    bookmark_folder_filter: Option<String>,
    editing_bookmark_id: Option<Uuid>,
    editing_bookmark_pinned: bool,
    bookmark_edit_title: Entity<TextInput>,
    bookmark_edit_url: Entity<TextInput>,
    bookmark_edit_folder: Entity<TextInput>,
    bookmarks_bar_scroll: ScrollHandle,
    bookmarks_panel_scroll: ScrollHandle,
    bookmarks_io_lock: Arc<parking_lot::Mutex<()>>,
    // 1Password
    op_status: Option<OnePasswordStatus>,
    op_loading: bool,
    op_action_busy_id: Option<String>,
    op_logins: Vec<OnePasswordLoginSummary>,
    op_error: Option<String>,
    op_search_input: Entity<TextInput>,
    op_search_query: String,
    op_panel_scroll: ScrollHandle,
    tab_scroll_handle: ScrollHandle,
    compact_toolbar: bool,
    body_scroll: ScrollHandle,
    context_menu: ContextMenu<Self>,
    agent_popover: Popup<()>,
    toast: Option<String>,
    url_input_focused: bool,
    form_input_focused: bool,
    refs_filter_focused: bool,
    side_input_focused: bool,
    last_tab_key: TabKey,
    last_tab_url: String,
    webviews: Rc<RefCell<HashMap<TabKey, NativeWebView>>>,
    pending_loads: Rc<RefCell<HashMap<TabKey, String>>>,
    host_visible: Rc<Cell<bool>>,
    host_attached: bool,
    active_progress: f64,
    was_loading: bool,
    last_dom_sync_url: HashMap<TabKey, String>,
    agent_control_until_ms: u64,
    agent_control_label: String,
    poll_tick_counter: u8,
    pub focus_handle: FocusHandle,
    _poll_task: Task<()>,
    _bookmarks_load_task: Option<Task<()>>,
    _op_load_task: Option<Task<()>>,
    _op_action_task: Option<Task<()>>,
    _nav_task: Option<Task<()>>,
    _toast_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for BrowserView {
    fn drop(&mut self) {
        self.detach_host();
    }
}

impl EventEmitter<BrowserViewEvent> for BrowserView {}

impl Focusable for BrowserView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BrowserView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        bridge: Arc<BrowserControlBridge>,
        initial_url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host_attached = is_native_webview_supported();
        if host_attached {
            bridge.attach_webview_host();
        }
        let focus_handle = cx.focus_handle();
        let bt = bezel_theme(cx);
        let mono_font = ui_font_mono(&bt);
        let snapshot = bridge.snapshot();
        let initial_rev = snapshot.revision;
        let last_tab_key = snapshot.active_tab_id.as_u64_pair();
        let start_url = initial_url
            .clone()
            .map(|u| resolve_omnibox_input(&u))
            .or_else(|| snapshot.active_tab().map(|t| t.url.clone()))
            .unwrap_or_else(|| "about:meridian".to_string());

        let url_input = cx.new(|cx| {
            let mut input = TextInput::new(
                "Search Google or enter URL (e.g. localhost:3000, docs.rs)",
                cx,
            )
            .with_font_size(px(12.0));
            input.set_value(start_url.clone(), cx);
            input
        });

        let form_input = cx.new(|cx| {
            TextInput::new("Type value and press Enter to submit…", cx).with_font_size(px(12.0))
        });

        let refs_filter_input = cx.new(|cx| {
            TextInput::new("Filter refs by label, role, href, or [id]…", cx)
                .with_font_size(px(11.5))
                .with_font_family(mono_font.clone())
        });

        let bookmark_search_input = cx.new(|cx| {
            TextInput::new("Search bookmarks…", cx).with_font_size(px(11.5))
        });
        let bookmark_edit_title = cx.new(|cx| {
            TextInput::new("Bookmark title", cx).with_font_size(px(11.5))
        });
        let bookmark_edit_url = cx.new(|cx| {
            TextInput::new("https://example.com", cx)
                .with_font_size(px(11.0))
                .with_font_family(mono_font)
        });
        let bookmark_edit_folder = cx.new(|cx| {
            TextInput::new("Folder (optional, e.g. Work)", cx).with_font_size(px(11.5))
        });
        let op_search_input = cx.new(|cx| {
            TextInput::new("Search logins…", cx).with_font_size(px(11.5))
        });

        let url_focus_handle = url_input.read(cx).focus_handle(cx);
        let form_focus_handle = form_input.read(cx).focus_handle(cx);
        let refs_filter_focus_handle = refs_filter_input.read(cx).focus_handle(cx);
        let bm_search_focus_handle = bookmark_search_input.read(cx).focus_handle(cx);
        let bm_edit_title_focus_handle = bookmark_edit_title.read(cx).focus_handle(cx);
        let bm_edit_url_focus_handle = bookmark_edit_url.read(cx).focus_handle(cx);
        let bm_edit_folder_focus_handle = bookmark_edit_folder.read(cx).focus_handle(cx);
        let op_search_focus_handle = op_search_input.read(cx).focus_handle(cx);

        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|_, cx| cx.notify())];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, window, cx| {
            focus_parent_window_view(window);
            cx.emit(BrowserViewEvent::Focused(this.pane_id));
        });
        let url_focus_sub = cx.on_focus_in(&url_focus_handle, window, |this, window, cx| {
            focus_parent_window_view(window);
            this.url_input.update(cx, |inp, cx| inp.select_all_text(cx));
        });
        let form_focus_sub = cx.on_focus_in(&form_focus_handle, window, |_, window, _| {
            focus_parent_window_view(window);
        });
        let refs_filter_focus_sub =
            cx.on_focus_in(&refs_filter_focus_handle, window, |_, window, _| {
                focus_parent_window_view(window);
            });
        let bm_search_focus_sub = cx.on_focus_in(&bm_search_focus_handle, window, |_, window, _| {
            focus_parent_window_view(window);
        });
        let bm_edit_title_focus_sub =
            cx.on_focus_in(&bm_edit_title_focus_handle, window, |_, window, _| {
                focus_parent_window_view(window);
            });
        let bm_edit_url_focus_sub =
            cx.on_focus_in(&bm_edit_url_focus_handle, window, |_, window, _| {
                focus_parent_window_view(window);
            });
        let bm_edit_folder_focus_sub =
            cx.on_focus_in(&bm_edit_folder_focus_handle, window, |_, window, _| {
                focus_parent_window_view(window);
            });
        let op_search_focus_sub = cx.on_focus_in(&op_search_focus_handle, window, |_, window, _| {
            focus_parent_window_view(window);
        });

        let url_sub = cx.subscribe_in(&url_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Submit => {
                    let raw = this.url_input.read(cx).value().trim().to_string();
                    if !raw.is_empty() {
                        this.dismiss_overlays(cx);
                        window.focus(&this.focus_handle, cx);
                        this.navigate_in_window(raw, window, cx);
                    }
                }
                TextInputEvent::Cancel if !this.dismiss_overlays(cx) => {
                    this.blur_url_input_to_page(window, cx);
                }
                _ => {}
            }
        });
        let form_sub = cx.subscribe_in(&form_input, window, |this, _, event, window, cx| {
            match event {
                TextInputEvent::Submit => {
                    this.submit_active_form_input(Some(window), cx);
                }
                TextInputEvent::Cancel => {
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            }
        });
        let refs_filter_sub =
            cx.subscribe_in(&refs_filter_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Changed => {
                        this.refs_filter_query =
                            this.refs_filter_input.read(cx).value().to_string();
                        cx.notify();
                    }
                    TextInputEvent::Cancel => {
                        if !this.refs_filter_query.is_empty() {
                            this.clear_refs_filter(cx);
                        } else {
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            });
        let bm_search_sub = cx.subscribe_in(
            &bookmark_search_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Changed => {
                    this.bookmark_search_query =
                        this.bookmark_search_input.read(cx).value().to_string();
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    if !this.bookmark_search_query.is_empty() {
                        this.clear_bookmark_search(cx);
                    } else {
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        let bm_edit_title_sub = cx.subscribe_in(
            &bookmark_edit_title,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.save_editing_bookmark(Some(window), cx),
                TextInputEvent::Cancel => this.cancel_editing_bookmark(Some(window), cx),
                _ => {}
            },
        );
        let bm_edit_url_sub = cx.subscribe_in(
            &bookmark_edit_url,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.save_editing_bookmark(Some(window), cx),
                TextInputEvent::Cancel => this.cancel_editing_bookmark(Some(window), cx),
                _ => {}
            },
        );
        let bm_edit_folder_sub = cx.subscribe_in(
            &bookmark_edit_folder,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.save_editing_bookmark(Some(window), cx),
                TextInputEvent::Cancel => this.cancel_editing_bookmark(Some(window), cx),
                _ => {}
            },
        );
        let op_search_sub = cx.subscribe_in(
            &op_search_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Changed => {
                    this.op_search_query = this.op_search_input.read(cx).value().to_string();
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    if !this.op_search_query.is_empty() {
                        this.clear_op_search(cx);
                    } else {
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                }
                _ => {}
            },
        );

        subscriptions.extend([
            focus_in_sub,
            url_focus_sub,
            form_focus_sub,
            refs_filter_focus_sub,
            bm_search_focus_sub,
            bm_edit_title_focus_sub,
            bm_edit_url_focus_sub,
            bm_edit_folder_focus_sub,
            op_search_focus_sub,
            url_sub,
            form_sub,
            refs_filter_sub,
            bm_search_sub,
            bm_edit_title_sub,
            bm_edit_url_sub,
            bm_edit_folder_sub,
            op_search_sub,
        ]);

        // Load bookmarks asynchronously off the UI thread; never touch disk inside render().
        let bookmarks_io_lock = Arc::new(parking_lot::Mutex::new(()));
        let load_lock = Arc::clone(&bookmarks_io_lock);
        let bookmarks_load_task = cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let _guard = load_lock.lock();
                    default_bookmarks_path()
                        .map(|path| load_browser_bookmarks(&path))
                        .unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if !view.bookmarks_mutated {
                    view.bookmarks = loaded;
                    cx.notify();
                }
            });
        });

        // 80ms bridge-drain loop (throttles idle WKWebView state polls to ~240ms) and only
        // calls cx.notify() when state actually changed.
        let poll_task = cx.spawn_in(window, async move |this, cx| {
            let mut last_rev = initial_rev;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let alive = this
                    .update_in(cx, |view, window, cx| {
                        view.poll_live_state(&mut last_rev, window, cx);
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        });

        let active_form_ref = snapshot
            .active_tab()
            .and_then(|t| collect_page_inputs(&t.blocks).first().map(|i| i.ref_id));

        let mut view = Self {
            pane_id,
            root_dir,
            bridge,
            snapshot,
            url_input,
            form_input,
            refs_filter_input,
            refs_filter_query: String::new(),
            active_form_ref,
            mode: BrowserRenderMode::Web,
            side_panel: BrowserSidePanel::None,
            bookmarks: Vec::new(),
            bookmarks_mutated: false,
            bookmark_search_input,
            bookmark_search_query: String::new(),
            bookmark_folder_filter: None,
            editing_bookmark_id: None,
            editing_bookmark_pinned: true,
            bookmark_edit_title,
            bookmark_edit_url,
            bookmark_edit_folder,
            bookmarks_bar_scroll: ScrollHandle::new(),
            bookmarks_panel_scroll: ScrollHandle::new(),
            bookmarks_io_lock,
            op_status: None,
            op_loading: false,
            op_action_busy_id: None,
            op_logins: Vec::new(),
            op_error: None,
            op_search_input,
            op_search_query: String::new(),
            op_panel_scroll: ScrollHandle::new(),
            tab_scroll_handle: ScrollHandle::new(),
            compact_toolbar: false,
            body_scroll: ScrollHandle::new(),
            context_menu: ContextMenu::default(),
            agent_popover: Popup::default(),
            toast: None,
            url_input_focused: false,
            form_input_focused: false,
            refs_filter_focused: false,
            side_input_focused: false,
            last_tab_key,
            last_tab_url: start_url,
            webviews: Rc::new(RefCell::new(HashMap::new())),
            pending_loads: Rc::new(RefCell::new(HashMap::new())),
            host_visible: Rc::new(Cell::new(true)),
            host_attached,
            active_progress: 0.0,
            was_loading: false,
            last_dom_sync_url: HashMap::new(),
            agent_control_until_ms: 0,
            agent_control_label: String::new(),
            poll_tick_counter: 0,
            focus_handle,
            _poll_task: poll_task,
            _bookmarks_load_task: Some(bookmarks_load_task),
            _op_load_task: None,
            _op_action_task: None,
            _nav_task: None,
            _toast_task: None,
            _subscriptions: subscriptions,
        };

        if let Some(url) = initial_url
            && !url.trim().is_empty()
        {
            view.navigate_in_window(url, window, cx);
        }
        view
    }

    /// Synchronously detaches all native `WKWebView` subviews and decrements the bridge's
    /// attached host counter (idempotent; also invoked on `Drop`).
    pub fn detach_host(&mut self) {
        self.host_visible.set(false);
        self.webviews.borrow_mut().clear();
        if self.host_attached {
            self.host_attached = false;
            self.bridge.detach_webview_host();
        }
    }

    /// Controls whether native `WKWebView` subviews hosted by this `BrowserView` are allowed
    /// to be visible. Immediately hides all hosted `WKWebView`s when `false` (e.g., when
    /// overlays, Primary Views, maximized other panes, or inactive tabs/spaces obscure this pane).
    pub fn set_host_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let prev = self.host_visible.replace(visible);
        if prev == visible {
            return;
        }
        if !visible {
            self.hide_all_webviews();
        } else {
            cx.notify();
        }
    }

    fn hide_all_webviews(&self) {
        let mut map = self.webviews.borrow_mut();
        for wv in map.values_mut() {
            wv.set_visible(false);
        }
    }

    fn dismiss_overlays(&mut self, cx: &mut Context<Self>) -> bool {
        let mut dismissed = false;
        if self.agent_popover.is_open() {
            popover::close_popup(self, cx, |v| &mut v.agent_popover);
            dismissed = true;
        }
        if self.context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.context_menu, cx);
            dismissed = true;
        }
        dismissed
    }

    fn toggle_agent_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.agent_popover.take_press_was_open() || self.agent_popover.is_open() {
            popover::close_popup(self, cx, |v| &mut v.agent_popover);
            return;
        }
        if self.context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.context_menu, cx);
        }
        self.agent_popover.open(());
        self.hide_all_webviews();
        focus_parent_window_view(window);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn blur_url_input_to_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_url = self
            .snapshot
            .active_tab()
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "about:meridian".to_string());
        if self.url_input.read(cx).value() != active_url {
            self.url_input
                .update(cx, |inp, cx| inp.set_value(active_url, cx));
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn focus_url_omnibox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_overlays(cx);
        focus_parent_window_view(window);
        self.url_input.update(cx, |inp, cx| {
            inp.focus(window, cx);
            inp.select_all_text(cx);
        });
        cx.notify();
    }

    fn clear_refs_filter(&mut self, cx: &mut Context<Self>) {
        self.refs_filter_query.clear();
        self.refs_filter_input.update(cx, |inp, cx| inp.clear(cx));
        cx.notify();
    }

    fn open_new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_overlays(cx);
        self.bridge.new_tab(None, "user");
        self.sync_from_bridge(Some(window), true, cx);
        self.focus_url_omnibox(window, cx);
    }

    fn close_tab_by_key(
        &mut self,
        tab_key: TabKey,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(tid) = self
            .snapshot
            .tabs
            .iter()
            .find(|t| t.id.as_u64_pair() == tab_key)
            .map(|t| t.id)
        else {
            return;
        };
        self.webviews.borrow_mut().remove(&tab_key);
        self.pending_loads.borrow_mut().remove(&tab_key);
        self.last_dom_sync_url.remove(&tab_key);
        self.bridge.close_tab(tid);
        self.sync_from_bridge(window, true, cx);
    }

    fn close_other_tabs_by_key(
        &mut self,
        keep_key: TabKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(keep_tid) = self
            .snapshot
            .tabs
            .iter()
            .find(|t| t.id.as_u64_pair() == keep_key)
            .map(|t| t.id)
        else {
            return;
        };
        let other_tabs: Vec<(TabKey, _)> = self
            .snapshot
            .tabs
            .iter()
            .filter(|t| t.id != keep_tid)
            .map(|t| (t.id.as_u64_pair(), t.id))
            .collect();
        for (closed_key, tid) in other_tabs {
            self.webviews.borrow_mut().remove(&closed_key);
            self.pending_loads.borrow_mut().remove(&closed_key);
            self.last_dom_sync_url.remove(&closed_key);
            self.bridge.close_tab(tid);
        }
        self.bridge.select_tab(keep_tid);
        self.sync_from_bridge(Some(window), true, cx);
    }

    fn duplicate_tab_by_key(
        &mut self,
        source_key: TabKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_url = self
            .snapshot
            .tabs
            .iter()
            .find(|t| t.id.as_u64_pair() == source_key)
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "about:meridian".to_string());
        self.bridge.new_tab(None, "user");
        self.sync_from_bridge(Some(window), true, cx);
        if target_url != "about:meridian" && !target_url.trim().is_empty() {
            self.navigate_in_window(target_url, window, cx);
        }
    }

    fn select_tab_by_key(&mut self, tab_key: TabKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tid) = self
            .snapshot
            .tabs
            .iter()
            .find(|t| t.id.as_u64_pair() == tab_key)
            .map(|t| t.id)
        else {
            return;
        };
        self.dismiss_overlays(cx);
        self.bridge.select_tab(tid);
        self.sync_from_bridge(Some(window), true, cx);
    }

    fn set_render_mode(&mut self, mode: BrowserRenderMode, cx: &mut Context<Self>) {
        self.mode = mode;
        if mode != BrowserRenderMode::Web {
            self.hide_all_webviews();
            if let Some(tab) = self.snapshot.active_tab()
                && tab.url != "about:meridian"
            {
                self.request_live_dom_snapshot_for_active(tab.url.clone(), tab.title.clone());
            }
        }
        self.reset_scroll();
        cx.notify();
    }

    fn open_tab_context_menu(
        &mut self,
        tab_key: TabKey,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .snapshot
            .tabs
            .iter()
            .find(|t| t.id.as_u64_pair() == tab_key)
        else {
            return;
        };
        let url = tab.url.clone();
        let has_others = self.snapshot.tabs.len() > 1;
        let can_reload = url != "about:meridian";

        if self.agent_popover.is_open() {
            popover::close_popup(self, cx, |v| &mut v.agent_popover);
        }
        self.hide_all_webviews();
        focus_parent_window_view(window);

        let mut items: Vec<Item> = Vec::with_capacity(6);
        let mut actions: Vec<Option<BrowserTabMenuAction>> = Vec::with_capacity(6);

        items.push(
            Item::action("Reload")
                .with_icon(glyph::RefreshCw)
                .disabled(!can_reload),
        );
        actions.push(Some(BrowserTabMenuAction::Reload(tab_key)));

        items.push(Item::action("Duplicate Tab").with_icon(glyph::Copy));
        actions.push(Some(BrowserTabMenuAction::Duplicate(tab_key)));

        items.push(Item::action("Copy URL").with_icon(glyph::Link));
        actions.push(Some(BrowserTabMenuAction::CopyUrl(url)));

        items.push(Item::Separator);
        actions.push(None);

        items.push(Item::action("Close Tab").with_icon(glyph::X));
        actions.push(Some(BrowserTabMenuAction::Close(tab_key)));

        items.push(
            Item::action("Close Other Tabs")
                .with_icon(glyph::FileX)
                .disabled(!has_others),
        );
        actions.push(Some(BrowserTabMenuAction::CloseOthers(tab_key)));

        self.context_menu.open(
            (),
            Place::At(position),
            items,
            move |view, path_indices, window, cx| {
                let Some(&idx) = path_indices.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    BrowserTabMenuAction::Reload(tkey) => {
                        if view.snapshot.active_tab_id.as_u64_pair() != tkey {
                            view.select_tab_by_key(tkey, window, cx);
                        }
                        view.reload_async(Some(window), cx);
                    }
                    BrowserTabMenuAction::Duplicate(tkey) => {
                        view.duplicate_tab_by_key(tkey, window, cx);
                    }
                    BrowserTabMenuAction::CopyUrl(url_str) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url_str));
                        view.show_toast("Copied tab URL", cx);
                    }
                    BrowserTabMenuAction::Close(tkey) => {
                        view.close_tab_by_key(tkey, Some(window), cx);
                    }
                    BrowserTabMenuAction::CloseOthers(tkey) => {
                        view.close_other_tabs_by_key(tkey, window, cx);
                    }
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn handle_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        if !ks.modifiers.platform || ks.modifiers.alt || ks.modifiers.control {
            return;
        }
        let key = ks.key.to_ascii_lowercase();
        if ks.modifiers.shift {
            if key == "b" {
                self.toggle_bookmarks_bar(cx);
                cx.stop_propagation();
            }
            return;
        }
        match key.as_str() {
            "l" => {
                self.focus_url_omnibox(window, cx);
                cx.stop_propagation();
            }
            "t" => {
                self.open_new_tab(window, cx);
                cx.stop_propagation();
            }
            "w" => {
                let active_key = self.snapshot.active_tab_id.as_u64_pair();
                self.close_tab_by_key(active_key, Some(window), cx);
                cx.stop_propagation();
            }
            "r" => {
                self.reload_async(Some(window), cx);
                cx.stop_propagation();
            }
            "d" => {
                self.toggle_or_edit_bookmark_for_active_page(window, cx);
                cx.stop_propagation();
            }
            "\\" => {
                self.toggle_side_panel(BrowserSidePanel::OnePassword, window, cx);
                cx.stop_propagation();
            }
            "[" => {
                self.go_back_async(cx);
                cx.stop_propagation();
            }
            "]" => {
                self.go_forward_async(cx);
                cx.stop_propagation();
            }
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" => {
                if let Ok(digit) = key.parse::<u32>()
                    && let Some(idx) =
                        tab_index_for_shortcut_digit(digit, self.snapshot.tabs.len())
                    && let Some(tab) = self.snapshot.tabs.get(idx)
                {
                    let tkey = tab.id.as_u64_pair();
                    self.select_tab_by_key(tkey, window, cx);
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            if self.dismiss_overlays(cx) {
                cx.stop_propagation();
            } else if self.url_input_focused {
                self.blur_url_input_to_page(window, cx);
                cx.stop_propagation();
            } else if self.refs_filter_focused && !self.refs_filter_query.is_empty() {
                self.clear_refs_filter(cx);
                cx.stop_propagation();
            } else if !self.side_input_focused
                && !self.form_input_focused
                && !self.refs_filter_focused
                && self.side_panel != BrowserSidePanel::None
            {
                self.close_side_panel(cx);
                cx.stop_propagation();
            }
        }
    }

    fn open_url_in_new_tab(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_overlays(cx);
        self.bridge.new_tab(None, "user");
        self.sync_from_bridge(Some(window), true, cx);
        if url != "about:meridian" && !url.trim().is_empty() {
            self.navigate_in_window(url, window, cx);
        }
    }

    fn toggle_side_panel(
        &mut self,
        panel: BrowserSidePanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays(cx);
        if self.side_panel == panel {
            self.close_side_panel(cx);
            return;
        }
        self.side_panel = panel;
        if panel != BrowserSidePanel::Bookmarks {
            self.editing_bookmark_id = None;
        }
        focus_parent_window_view(window);
        if panel == BrowserSidePanel::OnePassword && self.op_status.is_none() && !self.op_loading {
            self.refresh_onepassword(cx);
        } else {
            cx.notify();
        }
    }

    fn close_side_panel(&mut self, cx: &mut Context<Self>) {
        self.side_panel = BrowserSidePanel::None;
        self.editing_bookmark_id = None;
        cx.notify();
    }

    fn bookmarks_bar_visible(&self, cx: &gpui::App) -> bool {
        cx.global::<AppThemeState>().settings.browser_bookmarks_bar
            .unwrap_or_else(|| self.bookmarks.iter().any(|b| b.pinned_to_bar))
    }

    fn toggle_bookmarks_bar(&mut self, cx: &mut Context<Self>) {
        cx.emit(BrowserViewEvent::SetBookmarksBar(!self.bookmarks_bar_visible(cx)));
    }

    fn persist_bookmarks(&mut self, cx: &mut Context<Self>) {
        self.bookmarks_mutated = true;
        let snapshot = self.bookmarks.clone();
        let save_lock = Arc::clone(&self.bookmarks_io_lock);
        cx.background_executor()
            .spawn(async move {
                let _guard = save_lock.lock();
                if let Some(path) = default_bookmarks_path() {
                    let _ = save_browser_bookmarks(&path, &snapshot);
                }
            })
            .detach();
    }

    fn clear_bookmark_search(&mut self, cx: &mut Context<Self>) {
        self.bookmark_search_query.clear();
        self.bookmark_search_input.update(cx, |inp, cx| inp.clear(cx));
        cx.notify();
    }

    fn clear_op_search(&mut self, cx: &mut Context<Self>) {
        self.op_search_query.clear();
        self.op_search_input.update(cx, |inp, cx| inp.clear(cx));
        cx.notify();
    }

    fn toggle_or_edit_bookmark_for_active_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.snapshot.active_tab().cloned() else {
            return;
        };
        if tab.url == "about:meridian" || tab.url.trim().is_empty() {
            self.show_toast("Navigate to a page to bookmark", cx);
            return;
        }
        if let Some(existing) = find_bookmark_by_url(&self.bookmarks, &tab.url).cloned() {
            self.begin_edit_bookmark(existing.id, window, cx);
            return;
        }
        let bookmark = BrowserBookmark {
            id: Uuid::new_v4(),
            title: bookmark_default_title(&tab.title, &tab.url),
            url: tab.url,
            folder: String::new(),
            pinned_to_bar: true,
            created_ms: now_unix_ms(),
        };
        self.bookmarks.push(bookmark);
        self.persist_bookmarks(cx);
        self.show_toast("Bookmarked!", cx);
    }

    fn begin_edit_bookmark(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bm) = self.bookmarks.iter().find(|b| b.id == id).cloned() else {
            return;
        };
        self.dismiss_overlays(cx);
        self.side_panel = BrowserSidePanel::Bookmarks;
        self.editing_bookmark_id = Some(id);
        self.editing_bookmark_pinned = bm.pinned_to_bar;
        self.bookmark_edit_title.update(cx, |inp, cx| {
            inp.set_value(bm.title, cx);
        });
        self.bookmark_edit_url.update(cx, |inp, cx| {
            inp.set_value(bm.url, cx);
        });
        self.bookmark_edit_folder.update(cx, |inp, cx| {
            inp.set_value(bm.folder, cx);
        });
        focus_parent_window_view(window);
        self.bookmark_edit_title.update(cx, |inp, cx| {
            inp.focus(window, cx);
            inp.select_all_text(cx);
        });
        cx.notify();
    }

    fn save_editing_bookmark(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(edit_id) = self.editing_bookmark_id else {
            return;
        };
        let raw_title = self.bookmark_edit_title.read(cx).value().trim().to_string();
        let raw_url = self.bookmark_edit_url.read(cx).value().trim().to_string();
        let raw_folder = self.bookmark_edit_folder.read(cx).value().trim().to_string();
        if raw_url.is_empty() {
            self.show_toast("Bookmark URL cannot be empty", cx);
            return;
        }
        let normalized_url = normalize_bookmark_url(&raw_url);
        let final_url = if normalized_url.is_empty() {
            raw_url
        } else {
            normalized_url
        };
        let final_title = if raw_title.is_empty() {
            bookmark_default_title("", &final_url)
        } else {
            raw_title
        };
        let pinned = self.editing_bookmark_pinned;
        if let Some(bm) = self.bookmarks.iter_mut().find(|b| b.id == edit_id) {
            bm.title = final_title;
            bm.url = final_url;
            bm.folder = raw_folder;
            bm.pinned_to_bar = pinned;
        }
        self.editing_bookmark_id = None;
        self.persist_bookmarks(cx);
        if let Some(w) = window {
            w.focus(&self.focus_handle, cx);
        }
        self.show_toast("Bookmark saved", cx);
    }

    fn cancel_editing_bookmark(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.editing_bookmark_id = None;
        if let Some(w) = window {
            w.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn set_bookmark_pinned(&mut self, id: Uuid, pinned: bool, cx: &mut Context<Self>) {
        if let Some(bm) = self.bookmarks.iter_mut().find(|b| b.id == id) {
            bm.pinned_to_bar = pinned;
        }
        if self.editing_bookmark_id == Some(id) {
            self.editing_bookmark_pinned = pinned;
        }
        self.persist_bookmarks(cx);
        self.show_toast(
            if pinned {
                "Pinned to Bookmarks Bar"
            } else {
                "Unpinned from Bookmarks Bar"
            },
            cx,
        );
    }

    fn delete_bookmark(&mut self, id: Uuid, cx: &mut Context<Self>) {
        self.bookmarks.retain(|b| b.id != id);
        if self.editing_bookmark_id == Some(id) {
            self.editing_bookmark_id = None;
        }
        self.persist_bookmarks(cx);
        self.show_toast("Bookmark removed", cx);
    }

    fn open_bookmark_context_menu(
        &mut self,
        bookmark_id: Uuid,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bm) = self.bookmarks.iter().find(|b| b.id == bookmark_id).cloned() else {
            return;
        };
        if self.agent_popover.is_open() {
            popover::close_popup(self, cx, |v| &mut v.agent_popover);
        }
        self.hide_all_webviews();
        focus_parent_window_view(window);

        let mut items: Vec<Item> = Vec::with_capacity(6);
        let mut actions: Vec<Option<BookmarkMenuAction>> = Vec::with_capacity(6);

        items.push(Item::action("Open in New Tab").with_icon(glyph::ExternalLink));
        actions.push(Some(BookmarkMenuAction::OpenInNewTab(bm.url.clone())));

        items.push(Item::action("Edit Bookmark").with_icon(glyph::Pencil));
        actions.push(Some(BookmarkMenuAction::Edit(bookmark_id)));

        items.push(Item::action("Copy URL").with_icon(glyph::Copy));
        actions.push(Some(BookmarkMenuAction::CopyUrl(bm.url)));

        items.push(Item::Separator);
        actions.push(None);

        items.push(Item::action("Unpin from Bar").with_icon(glyph::Pin));
        actions.push(Some(BookmarkMenuAction::UnpinFromBar(bookmark_id)));

        items.push(Item::action("Delete Bookmark").with_icon(glyph::Trash));
        actions.push(Some(BookmarkMenuAction::Delete(bookmark_id)));

        self.context_menu.open(
            (),
            Place::At(position),
            items,
            move |view, path_indices, window, cx| {
                let Some(&idx) = path_indices.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).cloned() else {
                    return;
                };
                match action {
                    BookmarkMenuAction::OpenInNewTab(url) => {
                        view.open_url_in_new_tab(url, window, cx);
                    }
                    BookmarkMenuAction::Edit(id) => {
                        view.begin_edit_bookmark(id, window, cx);
                    }
                    BookmarkMenuAction::CopyUrl(url) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url));
                        view.show_toast("Copied bookmark URL", cx);
                    }
                    BookmarkMenuAction::UnpinFromBar(id) => {
                        view.set_bookmark_pinned(id, false, cx);
                    }
                    BookmarkMenuAction::Delete(id) => {
                        view.delete_bookmark(id, cx);
                    }
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    fn refresh_onepassword(&mut self, cx: &mut Context<Self>) {
        if self.op_loading {
            return;
        }
        self.op_loading = true;
        self.op_error = None;
        cx.notify();

        self._op_load_task = Some(cx.spawn(async move |this, cx| {
            let (status, logins_res) = cx
                .background_executor()
                .spawn(async move {
                    let status = check_op_status();
                    let logins_res = if matches!(status, OnePasswordStatus::Ready { .. }) {
                        Some(list_op_logins())
                    } else {
                        None
                    };
                    (status, logins_res)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                view.op_loading = false;
                view.op_status = Some(status);
                match logins_res {
                    Some(Ok(logins)) => {
                        view.op_logins = logins;
                        view.op_error = None;
                    }
                    Some(Err(err)) => {
                        view.op_error = Some(err.to_string());
                    }
                    None => {
                        view.op_error = None;
                    }
                }
                cx.notify();
            });
        }));
    }

    fn autofill_op_login(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.op_action_busy_id.is_some() {
            return;
        }
        self.op_action_busy_id = Some(item_id.clone());
        self.op_error = None;
        cx.notify();

        let id_for_bg = item_id.clone();
        self._op_action_task = Some(cx.spawn(async move |this, cx| {
            let creds_res = cx
                .background_executor()
                .spawn(async move { fetch_op_login_credentials(&id_for_bg) })
                .await;

            let eval_rx = this
                .update(cx, |view, cx| match creds_res {
                    Ok(creds) => {
                        let script = build_autofill_javascript(
                            creds.username.as_deref(),
                            creds.password.as_deref(),
                        );
                        let tab_key = view.snapshot.active_tab_id.as_u64_pair();
                        let maybe_rx = if is_native_webview_supported() {
                            let map = view.webviews.borrow();
                            map.get(&tab_key).map(|wv| {
                                let (tx, rx) = smol::channel::bounded::<Option<String>>(1);
                                wv.eval_js_string(
                                    &script,
                                    Box::new(move |res| {
                                        let _ = tx.try_send(res);
                                    }),
                                );
                                rx
                            })
                        } else {
                            None
                        };
                        if let Some(rx) = maybe_rx {
                            Some((rx, creds.password))
                        } else {
                            view.op_action_busy_id = None;
                            if let Some(pw) = creds.password {
                                cx.write_to_clipboard(ClipboardItem::new_string(pw));
                                view.show_toast(
                                    "No login fields detected — password copied",
                                    cx,
                                );
                            } else {
                                view.show_toast("No active web page to autofill", cx);
                            }
                            None
                        }
                    }
                    Err(err) => {
                        view.op_action_busy_id = None;
                        view.op_error = Some(err.to_string());
                        view.show_toast("1Password fetch failed", cx);
                        None
                    }
                })
                .ok()
                .flatten();

            let Some((rx, fallback_password)) = eval_rx else {
                return;
            };

            let js_raw = smol::future::or(
                async { rx.recv().await.ok().flatten() },
                async {
                    cx.background_executor()
                        .timer(Duration::from_secs(4))
                        .await;
                    None
                },
            )
            .await;

            let outcome = parse_autofill_outcome(js_raw.as_deref());
            let _ = this.update(cx, |view, cx| {
                view.op_action_busy_id = None;
                match (outcome.filled_username, outcome.filled_password) {
                    (true, true) => view.show_toast("Autofilled username & password", cx),
                    (true, false) => {
                        view.show_toast("Autofilled username (continue to password step)", cx)
                    }
                    (false, true) => view.show_toast("Autofilled password", cx),
                    (false, false) => {
                        if let Some(pw) = fallback_password {
                            cx.write_to_clipboard(ClipboardItem::new_string(pw));
                            view.show_toast("No login fields detected — password copied", cx);
                        } else {
                            view.show_toast(
                                "No login fields detected on page — try Copy Password",
                                cx,
                            );
                        }
                    }
                }
            });
        }));
    }

    fn copy_op_username(
        &mut self,
        item_id: String,
        username_hint: String,
        cx: &mut Context<Self>,
    ) {
        if !username_hint.trim().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(username_hint));
            self.show_toast("Username copied", cx);
            return;
        }
        if self.op_action_busy_id.is_some() {
            return;
        }
        self.op_action_busy_id = Some(item_id.clone());
        self.op_error = None;
        cx.notify();

        let id_for_bg = item_id;
        self._op_action_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_op_login_credentials(&id_for_bg) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.op_action_busy_id = None;
                match res {
                    Ok(creds) => {
                        if let Some(user) = creds.username {
                            cx.write_to_clipboard(ClipboardItem::new_string(user));
                            view.show_toast("Username copied", cx);
                        } else {
                            view.show_toast("No username on this item", cx);
                        }
                    }
                    Err(err) => {
                        view.op_error = Some(err.to_string());
                        view.show_toast("Could not fetch username", cx);
                    }
                }
            });
        }));
    }

    fn copy_op_password(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.op_action_busy_id.is_some() {
            return;
        }
        self.op_action_busy_id = Some(item_id.clone());
        self.op_error = None;
        cx.notify();

        let id_for_bg = item_id;
        self._op_action_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_op_login_credentials(&id_for_bg) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.op_action_busy_id = None;
                match res {
                    Ok(creds) => {
                        if let Some(pw) = creds.password {
                            cx.write_to_clipboard(ClipboardItem::new_string(pw));
                            view.show_toast("Password copied", cx);
                        } else {
                            view.show_toast("No password on this item", cx);
                        }
                    }
                    Err(err) => {
                        view.op_error = Some(err.to_string());
                        view.show_toast("Could not fetch password", cx);
                    }
                }
            });
        }));
    }

    fn autofill_op_totp(&mut self, item_id: String, cx: &mut Context<Self>) {
        if self.op_action_busy_id.is_some() {
            return;
        }
        self.op_action_busy_id = Some(item_id.clone());
        self.op_error = None;
        cx.notify();

        let id_for_bg = item_id;
        self._op_action_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_op_totp_code(&id_for_bg) })
                .await;

            let maybe_rx = this
                .update(cx, |view, cx| match res {
                    Ok(otp) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(otp.clone()));
                        let script = build_totp_autofill_javascript(&otp);
                        let tab_key = view.snapshot.active_tab_id.as_u64_pair();
                        let rx_opt = if is_native_webview_supported() {
                            let map = view.webviews.borrow();
                            map.get(&tab_key).map(|wv| {
                                let (tx, rx) = smol::channel::bounded::<Option<String>>(1);
                                wv.eval_js_string(
                                    &script,
                                    Box::new(move |val| {
                                        let _ = tx.try_send(val);
                                    }),
                                );
                                rx
                            })
                        } else {
                            None
                        };
                        if rx_opt.is_none() {
                            view.op_action_busy_id = None;
                            view.show_toast("2FA code copied", cx);
                        }
                        rx_opt
                    }
                    Err(err) => {
                        view.op_action_busy_id = None;
                        view.op_error = Some(err.to_string());
                        view.show_toast("No 2FA code found", cx);
                        None
                    }
                })
                .ok()
                .flatten();

            let Some(rx) = maybe_rx else {
                return;
            };

            let js_raw = smol::future::or(
                async { rx.recv().await.ok().flatten() },
                async {
                    cx.background_executor()
                        .timer(Duration::from_secs(4))
                        .await;
                    None
                },
            )
            .await;

            let filled = parse_totp_outcome(js_raw.as_deref());
            let _ = this.update(cx, |view, cx| {
                view.op_action_busy_id = None;
                view.show_toast(
                    if filled {
                        "2FA code filled & copied"
                    } else {
                        "2FA code copied"
                    },
                    cx,
                );
            });
        }));
    }

    pub fn display_title(&self) -> SharedString {
        if let Some(tab) = self.snapshot.active_tab() {
            let clean = truncate_chars(&tab.title, 24);
            SharedString::from(format!("web · {clean}"))
        } else {
            SharedString::from("meridian browser")
        }
    }

    pub fn navigate_async(&mut self, url: String, cx: &mut Context<Self>) {
        let resolved = resolve_omnibox_input(&url);
        self.reset_scroll();

        if is_native_webview_supported() {
            let active_tab_id = self.snapshot.active_tab_id;
            let tab_key = active_tab_id.as_u64_pair();
            self.mode = BrowserRenderMode::Web;
            self.last_dom_sync_url.remove(&tab_key);
            self.bridge
                .begin_webview_navigation(active_tab_id, &resolved, "user");
            if resolved == "about:meridian" {
                self.pending_loads.borrow_mut().remove(&tab_key);
                self.webviews.borrow_mut().remove(&tab_key);
                self.active_progress = 0.0;
                self.was_loading = false;
            } else {
                self.active_progress = 0.08;
                self.was_loading = true;
                let mut map = self.webviews.borrow_mut();
                if let Some(wv) = map.get_mut(&tab_key) {
                    wv.ensure_nonzero_frame();
                    if !wv.load_url(&resolved) {
                        self.bridge
                            .set_tab_error(active_tab_id, format!("Invalid URL: {resolved}"));
                        self.active_progress = 0.0;
                        self.was_loading = false;
                    }
                } else {
                    self.pending_loads.borrow_mut().insert(tab_key, resolved);
                }
            }
            self.sync_from_bridge(None, true, cx);
            return;
        }

        let bridge = Arc::clone(&self.bridge);
        self._nav_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { bridge.navigate(&resolved, "user") })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_bridge(None, false, cx);
            });
        }));
    }

    pub fn navigate_in_window(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved = resolve_omnibox_input(&url);
        self.reset_scroll();

        if is_native_webview_supported() {
            let active_tab_id = self.snapshot.active_tab_id;
            let tab_key = active_tab_id.as_u64_pair();
            self.mode = BrowserRenderMode::Web;
            self.last_dom_sync_url.remove(&tab_key);
            self.bridge
                .begin_webview_navigation(active_tab_id, &resolved, "user");
            if resolved == "about:meridian" {
                self.pending_loads.borrow_mut().remove(&tab_key);
                self.webviews.borrow_mut().remove(&tab_key);
                self.active_progress = 0.0;
                self.was_loading = false;
            } else {
                self.active_progress = 0.08;
                self.was_loading = true;
                self.pending_loads.borrow_mut().remove(&tab_key);
                let mut map = self.webviews.borrow_mut();
                if !map.contains_key(&tab_key)
                    && let Some(wv) = NativeWebView::attach(window)
                {
                    map.insert(tab_key, wv);
                }
                if let Some(wv) = map.get_mut(&tab_key) {
                    wv.ensure_nonzero_frame();
                    if !wv.load_url(&resolved) {
                        self.bridge
                            .set_tab_error(active_tab_id, format!("Invalid URL: {resolved}"));
                        self.active_progress = 0.0;
                        self.was_loading = false;
                    }
                } else {
                    self.pending_loads.borrow_mut().insert(tab_key, resolved);
                }
            }
            self.sync_from_bridge(Some(window), true, cx);
            return;
        }

        self.navigate_async(resolved, cx);
    }

    fn poll_live_state(
        &mut self,
        last_rev: &mut u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut needs_notify = false;

        let pre_rev = self.bridge.revision();
        if pre_rev != *last_rev {
            *last_rev = pre_rev;
            self.sync_from_bridge(Some(window), false, cx);
        }

        if is_native_webview_supported() {
            // Hidden tabs also serve agent eval and capture requests.
            #[cfg(target_os = "macos")]
            self.webviews.borrow_mut().retain(|&(high, low), view| {
                if let Some(error) = view.pump() {
                    self.bridge.set_tab_error(Uuid::from_u64_pair(high, low), error);
                    needs_notify = true;
                }
                !view.is_closed()
            });
            let commands = self.bridge.drain_webview_commands();
            if !commands.is_empty() {
                let post_drain_rev = self.bridge.revision();
                if post_drain_rev != *last_rev {
                    *last_rev = post_drain_rev;
                    self.sync_from_bridge(Some(window), false, cx);
                }
                for cmd in commands {
                    self.execute_agent_command(cmd, window);
                    needs_notify = true;
                }
            }

            if self.agent_control_until_ms > 0 && now_unix_ms() >= self.agent_control_until_ms {
                self.agent_control_until_ms = 0;
                self.agent_control_label.clear();
                needs_notify = true;
            }

            self.poll_tick_counter = self.poll_tick_counter.wrapping_add(1);
            let should_poll_webview = self.was_loading || self.poll_tick_counter.is_multiple_of(3);

            let active_tab_id = self.snapshot.active_tab_id;
            let tab_key = active_tab_id.as_u64_pair();
            let active_is_start = self
                .snapshot
                .active_tab()
                .is_some_and(|t| t.url == "about:meridian");

            if !active_is_start && should_poll_webview {
                let maybe_state = {
                    let map = self.webviews.borrow();
                    map.get(&tab_key).map(NativeWebView::current_state)
                };
                if let Some(state) = maybe_state {
                    let next_progress = if state.is_loading {
                        state.estimated_progress.clamp(0.08, 1.0)
                    } else {
                        0.0
                    };
                    if (next_progress - self.active_progress).abs() > 0.01 {
                        self.active_progress = next_progress;
                        needs_notify = true;
                    }

                    let live_url = state
                        .url
                        .filter(|u| !u.trim().is_empty() && u != "about:blank")
                        .unwrap_or_default();
                    let live_title = state.title.unwrap_or_default();

                    if !live_url.is_empty() {
                        let meta_changed = self.bridge.sync_live_tab_metadata(
                            active_tab_id,
                            &live_url,
                            &live_title,
                            state.is_loading,
                            state.can_go_back,
                            state.can_go_forward,
                        );
                        if meta_changed {
                            needs_notify = true;
                        }

                        // Re-apply the translucent hazy overlay after navigation completes
                        // if an agent automation burst is still active.
                        if self.was_loading
                            && !state.is_loading
                            && now_unix_ms() < self.agent_control_until_ms
                        {
                            let label = if self.agent_control_label.is_empty() {
                                "Automating…"
                            } else {
                                self.agent_control_label.as_str()
                            };
                            if let Some(wv) = self.webviews.borrow().get(&tab_key) {
                                wv.eval_js(&build_agent_haze_show_js(label));
                            }
                        }

                        // Only run heavy 120KB outerHTML snapshots when Refs/Source view is active;
                        // normal Web browsing stays fast and glitch-free.
                        let should_snapshot = self.mode != BrowserRenderMode::Web
                            && !state.is_loading
                            && (self.was_loading
                                || self.last_dom_sync_url.get(&tab_key) != Some(&live_url));
                        if should_snapshot && live_url != "about:meridian" {
                            self.last_dom_sync_url.insert(tab_key, live_url.clone());
                            self.request_live_dom_snapshot_for_active(live_url, live_title);
                        }
                    } else if self.was_loading && !state.is_loading {
                        if self.bridge.clear_tab_loading(active_tab_id) {
                            needs_notify = true;
                        }
                        if self.active_progress > 0.0 {
                            self.active_progress = 0.0;
                            needs_notify = true;
                        }
                    }

                    self.was_loading = state.is_loading;
                }
            }
        }

        let current_rev = self.bridge.revision();
        if current_rev != *last_rev {
            *last_rev = current_rev;
            self.sync_from_bridge(Some(window), false, cx);
        } else if needs_notify {
            cx.notify();
        }
    }

    fn request_live_dom_snapshot_for_active(&self, url: String, title: String) {
        if !is_native_webview_supported() {
            return;
        }
        let tab_id = self.snapshot.active_tab_id;
        let tab_key = tab_id.as_u64_pair();
        let bridge = Arc::clone(&self.bridge);
        let map = self.webviews.borrow();
        if let Some(wv) = map.get(&tab_key) {
            wv.eval_js_string(
                DOM_SNAPSHOT_JS,
                Box::new(move |html_opt| {
                    if let Some(html) = html_opt
                        && !html.trim().is_empty()
                    {
                        bridge.sync_live_dom_snapshot(tab_id, &url, &title, &html);
                    }
                }),
            );
        }
    }

    fn mark_agent_automation(&mut self, tab_key: TabKey, label: &str, inject_haze: bool) {
        self.agent_control_until_ms = now_unix_ms().saturating_add(AGENT_HAZE_DURATION_MS);
        self.agent_control_label = label.to_string();
        if inject_haze
            && let Some(wv) = self.webviews.borrow().get(&tab_key)
        {
            wv.eval_js(&build_agent_haze_show_js(label));
        }
    }

    fn dismiss_agent_haze(&mut self, cx: &mut Context<Self>) {
        self.agent_control_until_ms = 0;
        self.agent_control_label.clear();
        for wv in self.webviews.borrow().values() {
            wv.eval_js(AGENT_HAZE_HIDE_JS);
        }
        cx.notify();
    }

    fn execute_agent_command(&mut self, cmd: BrowserWebViewCommand, window: &mut Window) {
        match cmd {
            BrowserWebViewCommand::Navigate { tab_id, url } => {
                let tab_key = tab_id.as_u64_pair();
                self.last_dom_sync_url.remove(&tab_key);
                if tab_id == self.snapshot.active_tab_id {
                    self.mode = BrowserRenderMode::Web;
                }
                if url == "about:meridian" {
                    self.pending_loads.borrow_mut().remove(&tab_key);
                    self.webviews.borrow_mut().remove(&tab_key);
                    return;
                }
                self.pending_loads.borrow_mut().remove(&tab_key);
                let mut map = self.webviews.borrow_mut();
                if !map.contains_key(&tab_key)
                    && let Some(wv) = NativeWebView::attach(window)
                {
                    map.insert(tab_key, wv);
                }
                if let Some(wv) = map.get_mut(&tab_key) {
                    wv.ensure_nonzero_frame();
                    if !wv.load_url(&url) {
                        self.bridge
                            .set_tab_error(tab_id, format!("Invalid URL: {url}"));
                        if tab_id == self.snapshot.active_tab_id {
                            self.active_progress = 0.0;
                            self.was_loading = false;
                        }
                    }
                } else {
                    self.pending_loads.borrow_mut().insert(tab_key, url);
                }
                drop(map);
                self.mark_agent_automation(tab_key, "Navigating…", true);
            }
            BrowserWebViewCommand::ClickRef {
                tab_id,
                label,
                href,
                ..
            } => {
                let tab_key = tab_id.as_u64_pair();
                let mut map = self.webviews.borrow_mut();
                if let Some(wv) = map.get_mut(&tab_key) {
                    let js_label =
                        serde_json::to_string(&label).unwrap_or_else(|_| "\"\"".to_string());
                    let js_href = serde_json::to_string(href.as_deref().unwrap_or(""))
                        .unwrap_or_else(|_| "\"\"".to_string());
                    let safe_fallback_href = href
                        .as_deref()
                        .filter(|h| is_safe_http_url(h))
                        .unwrap_or("");
                    let js_fallback_href = serde_json::to_string(safe_fallback_href)
                        .unwrap_or_else(|_| "\"\"".to_string());
                    let script = format!(
                        "(function(){{\
                           var targetHref={js_href};\
                           var safeFallbackHref={js_fallback_href};\
                           var targetLabel={js_label}.trim().toLowerCase();\
                           var nodes=Array.from(document.querySelectorAll('a,button,[role=\"button\"],input[type=\"submit\"]'));\
                           var match=null;\
                           if(targetHref){{\
                             match=nodes.find(function(n){{return n.href===targetHref||n.getAttribute('href')===targetHref;}});\
                           }}\
                           if(!match&&targetLabel){{\
                             match=nodes.find(function(n){{return (n.innerText||n.textContent||n.value||'').trim().toLowerCase()===targetLabel;}})\
                               ||nodes.find(function(n){{return (n.innerText||n.textContent||n.value||'').trim().toLowerCase().indexOf(targetLabel)!==-1;}});\
                           }}\
                           if(match){{match.click();return true;}}\
                           if(safeFallbackHref){{window.location.href=safeFallbackHref;return true;}}\
                           return false;\
                         }})();"
                    );
                    wv.eval_js(&script);
                } else if let Some(target_href) = href
                    && is_safe_http_url(&target_href)
                {
                    self.pending_loads.borrow_mut().insert(tab_key, target_href);
                }
            }
            BrowserWebViewCommand::TypeRef {
                tab_id,
                ref_id,
                text,
            } => {
                let tab_key = tab_id.as_u64_pair();
                let target_input = self
                    .snapshot
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .and_then(|t| {
                        collect_page_inputs(&t.blocks)
                            .into_iter()
                            .enumerate()
                            .find(|(_, inp)| inp.ref_id == ref_id)
                    });
                let map = self.webviews.borrow();
                if let Some(wv) = map.get(&tab_key) {
                    let (idx, name, placeholder) = target_input
                        .map(|(i, inp)| (i, inp.name, inp.placeholder))
                        .unwrap_or((0, String::new(), String::new()));
                    let js_text =
                        serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".to_string());
                    let js_name =
                        serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".to_string());
                    let js_placeholder =
                        serde_json::to_string(&placeholder).unwrap_or_else(|_| "\"\"".to_string());
                    let script = format!(
                        "(function(){{\
                           var inputs=Array.from(document.querySelectorAll('input:not([type=\"hidden\"]),textarea'));\
                           var el=null;\
                           if({js_name}){{el=inputs.find(function(i){{return i.name==={js_name}||i.id==={js_name};}});}}\
                           if(!el&&{js_placeholder}){{el=inputs.find(function(i){{return i.placeholder==={js_placeholder};}});}}\
                           if(!el){{el=inputs[{idx}]||inputs[0];}}\
                           if(el){{\
                             el.focus();\
                             el.value={js_text};\
                             el.dispatchEvent(new Event('input',{{bubbles:true}}));\
                             el.dispatchEvent(new Event('change',{{bubbles:true}}));\
                           }}\
                         }})();"
                    );
                    wv.eval_js(&script);
                }
            }
            BrowserWebViewCommand::SubmitRef {
                tab_id,
                ref_id,
                text,
                fallback_url,
            } => {
                let tab_key = tab_id.as_u64_pair();
                let target_input = self
                    .snapshot
                    .tabs
                    .iter()
                    .find(|t| t.id == tab_id)
                    .and_then(|t| {
                        collect_page_inputs(&t.blocks)
                            .into_iter()
                            .enumerate()
                            .find(|(_, inp)| inp.ref_id == ref_id)
                    });
                let mut map = self.webviews.borrow_mut();
                if let Some(wv) = map.get_mut(&tab_key) {
                    let (idx, name, placeholder) = target_input
                        .map(|(i, inp)| (i, inp.name, inp.placeholder))
                        .unwrap_or((0, String::new(), String::new()));
                    let js_text =
                        serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".to_string());
                    let js_name =
                        serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".to_string());
                    let js_placeholder =
                        serde_json::to_string(&placeholder).unwrap_or_else(|_| "\"\"".to_string());
                    let safe_fallback = fallback_url
                        .as_deref()
                        .filter(|u| is_safe_http_url(u))
                        .unwrap_or("");
                    let js_fallback = serde_json::to_string(safe_fallback)
                        .unwrap_or_else(|_| "\"\"".to_string());
                    let script = format!(
                        "(function(){{\
                           var inputs=Array.from(document.querySelectorAll('input:not([type=\"hidden\"]),textarea'));\
                           var el=null;\
                           if({js_name}){{el=inputs.find(function(i){{return i.name==={js_name}||i.id==={js_name};}});}}\
                           if(!el&&{js_placeholder}){{el=inputs.find(function(i){{return i.placeholder==={js_placeholder};}});}}\
                           if(!el){{el=inputs[{idx}]||inputs[0];}}\
                           if(el){{\
                             el.focus();\
                             el.value={js_text};\
                             el.dispatchEvent(new Event('input',{{bubbles:true}}));\
                             el.dispatchEvent(new Event('change',{{bubbles:true}}));\
                             if(el.form){{\
                               if(typeof el.form.requestSubmit==='function'){{el.form.requestSubmit();}}\
                               else{{el.form.submit();}}\
                               return;\
                             }}\
                           }}\
                           if({js_fallback}){{window.location.href={js_fallback};}}\
                         }})();"
                    );
                    wv.eval_js(&script);
                } else if let Some(fb) = fallback_url
                    && is_safe_http_url(&fb)
                {
                    self.pending_loads.borrow_mut().insert(tab_key, fb);
                }
            }
            BrowserWebViewCommand::GoBack { tab_id } => {
                let tab_key = tab_id.as_u64_pair();
                if let Some(wv) = self.webviews.borrow().get(&tab_key) {
                    wv.go_back();
                }
            }
            BrowserWebViewCommand::GoForward { tab_id } => {
                let tab_key = tab_id.as_u64_pair();
                if let Some(wv) = self.webviews.borrow().get(&tab_key) {
                    wv.go_forward();
                }
            }
            BrowserWebViewCommand::Reload { tab_id } => {
                let tab_key = tab_id.as_u64_pair();
                if let Some(wv) = self.webviews.borrow().get(&tab_key) {
                    wv.reload();
                }
            }
            BrowserWebViewCommand::CloseTab { tab_id } => {
                let tab_key = tab_id.as_u64_pair();
                self.pending_loads.borrow_mut().remove(&tab_key);
                self.last_dom_sync_url.remove(&tab_key);
                self.webviews.borrow_mut().remove(&tab_key);
            }
            BrowserWebViewCommand::Eval {
                tab_id,
                script,
                respond,
            } => {
                let tab_key = tab_id.as_u64_pair();
                let mut map = self.webviews.borrow_mut();
                if let std::collections::hash_map::Entry::Vacant(slot) = map.entry(tab_key) {
                    let pending_url = self
                        .pending_loads
                        .borrow_mut()
                        .remove(&tab_key)
                        .or_else(|| {
                            self.snapshot
                                .tabs
                                .iter()
                                .find(|t| t.id == tab_id && t.url != "about:meridian")
                                .map(|t| t.url.clone())
                        });
                    if let Some(url) = pending_url
                        && let Some(mut wv) = NativeWebView::attach(window)
                    {
                        wv.ensure_nonzero_frame();
                        let _ = wv.load_url(&url);
                        slot.insert(wv);
                    }
                }
                if let Some(wv) = map.get_mut(&tab_key) {
                    wv.ensure_nonzero_frame();
                    wv.eval_js_result(
                        &script,
                        Box::new(move |res| {
                            let _ = respond.send(res);
                        }),
                    );
                    drop(map);
                    self.mark_agent_automation(tab_key, "Automating…", true);
                } else {
                    let _ = respond.send(Err(
                        "Active tab is on the Meridian Start page; navigate to a URL first"
                            .to_string(),
                    ));
                }
            }
            BrowserWebViewCommand::Screenshot {
                tab_id,
                path,
                respond,
            } => {
                let tab_key = tab_id.as_u64_pair();
                let mut map = self.webviews.borrow_mut();
                if let Some(wv) = map.get_mut(&tab_key) {
                    wv.ensure_nonzero_frame();
                    // Hide the agent haze briefly so screenshots capture the clean webpage.
                    wv.eval_js(AGENT_HAZE_HIDE_JS);
                    wv.take_screenshot_png(
                        path,
                        Box::new(move |res| {
                            let _ = respond.send(res);
                        }),
                    );
                    drop(map);
                    self.mark_agent_automation(tab_key, "Capturing…", false);
                } else {
                    let _ = respond.send(Err(
                        "Active tab has no loaded page to screenshot; navigate to a URL first"
                            .to_string(),
                    ));
                }
            }
        }
    }

    fn reset_scroll(&self) {
        self.body_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    fn sync_from_bridge(
        &mut self,
        window: Option<&mut Window>,
        force_url_sync: bool,
        cx: &mut Context<Self>,
    ) {
        let snap = self.bridge.snapshot();
        let valid_tab_keys: HashSet<TabKey> =
            snap.tabs.iter().map(|t| t.id.as_u64_pair()).collect();
        self.webviews
            .borrow_mut()
            .retain(|key, _| valid_tab_keys.contains(key));
        self.pending_loads
            .borrow_mut()
            .retain(|key, _| valid_tab_keys.contains(key));
        self.last_dom_sync_url
            .retain(|key, _| valid_tab_keys.contains(key));

        let url_focused = window
            .as_deref()
            .map(|w| self.url_input.read(cx).focus_handle(cx).is_focused(w))
            .unwrap_or(self.url_input_focused);
        let form_focused = window
            .as_deref()
            .map(|w| self.form_input.read(cx).focus_handle(cx).is_focused(w))
            .unwrap_or(self.form_input_focused);

        let next_tab_key = snap.active_tab_id.as_u64_pair();
        let next_tab_url = snap
            .active_tab()
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "about:meridian".to_string());
        let tab_changed = next_tab_key != self.last_tab_key;
        let url_changed = next_tab_url != self.last_tab_url;

        if tab_changed || url_changed {
            self.reset_scroll();
            self.last_tab_key = next_tab_key;
            self.last_tab_url = next_tab_url.clone();
        }

        if (force_url_sync || !url_focused) && self.url_input.read(cx).value() != next_tab_url {
            self.url_input
                .update(cx, |inp, cx| inp.set_value(next_tab_url, cx));
        }

        let inputs = snap
            .active_tab()
            .map(|t| collect_page_inputs(&t.blocks))
            .unwrap_or_default();
        if let Some(first) = inputs.first() {
            let current_valid = self
                .active_form_ref
                .and_then(|rid| inputs.iter().find(|i| i.ref_id == rid));
            let selected = match current_valid {
                Some(found) => found,
                None => {
                    self.active_form_ref = Some(first.ref_id);
                    first
                }
            };
            if (tab_changed || url_changed || current_valid.is_none()) && !form_focused {
                let next_val = selected.value.clone();
                if self.form_input.read(cx).value() != next_val {
                    self.form_input
                        .update(cx, |inp, cx| inp.set_value(next_val, cx));
                }
            }
        } else if self.active_form_ref.is_some() {
            self.active_form_ref = None;
            if !form_focused {
                self.form_input.update(cx, |inp, cx| inp.clear(cx));
            }
        }

        self.snapshot = snap;
        cx.notify();
    }

    fn show_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(message.into());
        cx.notify();
        self._toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2500))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.toast = None;
                cx.notify();
            });
        }));
    }

    fn select_form_input(
        &mut self,
        ref_id: usize,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_form_ref = Some(ref_id);
        self.mode = BrowserRenderMode::Refs;
        self.hide_all_webviews();
        focus_parent_window_view(window);
        self.form_input.update(cx, |inp, cx| {
            inp.set_value(value, cx);
            inp.focus(window, cx);
            inp.select_all_text(cx);
        });
        cx.notify();
    }

    fn submit_active_form_input(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(ref_id) = self.active_form_ref.or_else(|| {
            self.snapshot
                .active_tab()
                .and_then(|t| collect_page_inputs(&t.blocks).first().map(|i| i.ref_id))
        }) else {
            return;
        };
        let value = self.form_input.read(cx).value().to_string();
        self.submit_input_ref_async(ref_id, value, window, cx);
    }

    fn submit_input_ref_async(
        &mut self,
        ref_id: usize,
        text: String,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.reset_scroll();
        if is_native_webview_supported() {
            let tab_id = self.snapshot.active_tab_id;
            let tab_key = tab_id.as_u64_pair();
            if self.webviews.borrow().contains_key(&tab_key) {
                let _ = self.bridge.type_into_ref(ref_id, &text, "user");
                if let Some(w) = window {
                    self.mode = BrowserRenderMode::Web;
                    self.execute_agent_command(
                        BrowserWebViewCommand::SubmitRef {
                            tab_id,
                            ref_id,
                            text,
                            fallback_url: None,
                        },
                        w,
                    );
                    cx.notify();
                }
            }
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        self._nav_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { bridge.submit_input_ref(ref_id, &text, "user") })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_bridge(None, false, cx);
                if let Err(err) = result {
                    view.show_toast(format!("Submit failed: {err}"), cx);
                }
            });
        }));
    }

    fn click_ref_async(
        &mut self,
        ref_id: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.reset_scroll();
        if is_native_webview_supported() {
            let tab_id = self.snapshot.active_tab_id;
            let elem = self
                .snapshot
                .active_tab()
                .and_then(|t| t.interactive.iter().find(|e| e.ref_id == ref_id).cloned());
            if let (Some(elem), Some(w)) = (elem, window) {
                self.mode = BrowserRenderMode::Web;
                self.execute_agent_command(
                    BrowserWebViewCommand::ClickRef {
                        tab_id,
                        ref_id,
                        label: elem.label,
                        href: elem.href,
                    },
                    w,
                );
                cx.notify();
            }
            return;
        }
        let bridge = Arc::clone(&self.bridge);
        self._nav_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { bridge.click_ref(ref_id, "user") })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_bridge(None, false, cx);
            });
        }));
    }

    fn go_back_async(&mut self, cx: &mut Context<Self>) {
        if is_native_webview_supported() {
            let tab_key = self.snapshot.active_tab_id.as_u64_pair();
            let map = self.webviews.borrow();
            if let Some(wv) = map.get(&tab_key)
                && wv.current_state().can_go_back
            {
                wv.go_back();
                self.mode = BrowserRenderMode::Web;
                self.active_progress = 0.12;
                cx.notify();
            }
            return;
        }
        let can_back = self
            .snapshot
            .active_tab()
            .is_some_and(term_core::BrowserTab::can_go_back);
        if !can_back {
            return;
        }
        self.reset_scroll();
        let bridge = Arc::clone(&self.bridge);
        self._nav_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { bridge.go_back("user") })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_bridge(None, false, cx);
            });
        }));
    }

    fn go_forward_async(&mut self, cx: &mut Context<Self>) {
        if is_native_webview_supported() {
            let tab_key = self.snapshot.active_tab_id.as_u64_pair();
            let map = self.webviews.borrow();
            if let Some(wv) = map.get(&tab_key)
                && wv.current_state().can_go_forward
            {
                wv.go_forward();
                self.mode = BrowserRenderMode::Web;
                self.active_progress = 0.12;
                cx.notify();
            }
            return;
        }
        let can_fwd = self
            .snapshot
            .active_tab()
            .is_some_and(term_core::BrowserTab::can_go_forward);
        if !can_fwd {
            return;
        }
        self.reset_scroll();
        let bridge = Arc::clone(&self.bridge);
        self._nav_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { bridge.go_forward("user") })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_bridge(None, false, cx);
            });
        }));
    }

    fn reload_async(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if is_native_webview_supported() {
            let active_url = self
                .snapshot
                .active_tab()
                .map(|t| t.url.clone())
                .unwrap_or_else(|| "about:meridian".to_string());
            if active_url == "about:meridian" {
                return;
            }
            let tab_key = self.snapshot.active_tab_id.as_u64_pair();
            self.last_dom_sync_url.remove(&tab_key);
            let has_wv = {
                let map = self.webviews.borrow();
                if let Some(wv) = map.get(&tab_key) {
                    wv.reload();
                    true
                } else {
                    false
                }
            };
            if has_wv {
                self.active_progress = 0.12;
                self.was_loading = true;
                cx.notify();
                return;
            }
            if let Some(w) = window {
                self.navigate_in_window(active_url, w, cx);
            } else {
                self.navigate_async(active_url, cx);
            }
            return;
        }
        self.reset_scroll();
        let bridge = Arc::clone(&self.bridge);
        self._nav_task = Some(cx.spawn(async move |this, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { bridge.reload("user") })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_from_bridge(None, false, cx);
            });
        }));
    }

    fn open_in_system_browser(&self) {
        if let Some(tab) = self.snapshot.active_tab()
            && is_safe_http_url(&tab.url)
        {
            let _ = Command::new("open").arg(tab.url.trim()).spawn();
        }
    }

    fn copy_agent_api(&mut self, cx: &mut Context<Self>) {
        let instructions = self.bridge.agent_instructions_prompt();
        cx.write_to_clipboard(ClipboardItem::new_string(instructions));
        self.show_toast("Copied Agent Bridge URL & token", cx);
    }

    fn ask_agent_to_control(&self, cx: &mut Context<Self>) {
        let active_url = self
            .snapshot
            .active_tab()
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "about:meridian".to_string());
        let prompt = format!(
            "Inspect and interact with the currently open Meridian Browser tab ({active_url}).\n\n{}",
            self.bridge.agent_instructions_prompt()
        );
        cx.emit(BrowserViewEvent::AskAgentWithBrowser {
            cwd: self.root_dir.clone(),
            prompt,
        });
    }

    fn render_agent_bridge_popover(
        &self,
        bt: &BezelTheme,
        pane_key: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let last_action = self.snapshot.action_log.last();
        let active_refs = self
            .snapshot
            .active_tab()
            .map(|t| t.interactive.len())
            .unwrap_or(0);

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("br-agent-popover-card", pane_key))
                .w(px(300.0))
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(status_dot(bt.success))
                                .child(
                                    div()
                                        .text_style(TextStyle::Body)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("Agent Control Bridge"),
                                ),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.surface_raised)
                                .border_1()
                                .border_color(bt.border_faint)
                                .font_family(font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_muted)
                                .child(format!("{active_refs} refs")),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(BezelTheme::control_radius()))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border)
                        .font_family(font_mono)
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .truncate()
                        .child(self.bridge.endpoint_url.clone()),
                )
                .child(
                    div()
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .child(
                            last_action
                                .map(|a| format!("Last action: [{}] {}", a.actor, a.summary))
                                .unwrap_or_else(|| {
                                    "Live local control channel for inspecting DOM refs, clicking links, and filling forms."
                                        .to_string()
                                }),
                        ),
                )
                .child(popover::divider(bt))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            bt.button("", ButtonStyle::Secondary, None)
                                .id(("br-pop-copy-api", pane_key))
                                .h(px(26.0))
                                .px(px(9.0))
                                .gap(px(5.0))
                                .text_size(px(11.5))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    popover::close_popup(this, cx, |v| &mut v.agent_popover);
                                    this.copy_agent_api(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Copy)
                                        .size(px(12.0))
                                        .text_color(bt.text_muted),
                                )
                                .child("Copy API"),
                        )
                        .child(
                            bt.button("", ButtonStyle::Prominent, None)
                                .id(("br-pop-ask-agent", pane_key))
                                .h(px(26.0))
                                .px(px(10.0))
                                .gap(px(5.0))
                                .text_size(px(11.5))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    popover::close_popup(this, cx, |v| &mut v.agent_popover);
                                    this.ask_agent_to_control(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Sparkles)
                                        .size(px(12.0))
                                        .text_color(bt.on_solid),
                                )
                                .child("Ask Agent"),
                        ),
                ),
            |v| &mut v.agent_popover,
            cx,
        );

        popover::anchored_menu_below_end(
            format!("br-agent-pop-{pane_key}"),
            card.into_any_element(),
            self.agent_popover.closing_since(),
        )
    }

    fn render_start_page(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let accent_color = if bt.accent.s > 0.01 {
            bt.accent
        } else {
            bt.text
        };
        let shortcuts = [
            ("google.com", "Search & web apps", "https://www.google.com"),
            ("github.com", "Repositories, PRs & issues", "https://github.com"),
            ("docs.rs", "Rust crate documentation", "https://docs.rs"),
            ("localhost:3000", "Local dev server", "http://localhost:3000"),
            ("localhost:5173", "Vite / frontend app", "http://localhost:5173"),
            ("localhost:8080", "Local API / preview", "http://localhost:8080"),
        ];
        let last_action = self.snapshot.action_log.last();

        div()
            .w_full()
            .max_w(px(740.0))
            .mx_auto()
            .px(px(28.0))
            .py(px(32.0))
            .flex()
            .flex_col()
            .gap(px(22.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .size(px(36.0))
                                    .rounded(px(BezelTheme::panel_radius()))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        bicons::icon(glyph::Globe)
                                            .size(px(18.0))
                                            .text_color(accent_color),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_style(TextStyle::Title)
                                            .text_color(bt.text)
                                            .child("Meridian"),
                                    )
                                    .child(
                                        div()
                                            .text_style(TextStyle::Callout)
                                            .text_color(bt.text_muted)
                                            .child(if self.compact_toolbar {
                                                "Dev Launchpad"
                                            } else {
                                                "Dev Launchpad & Live Agent-Aware Browser"
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_none()
                            .child(popover::kbd_hint(bt, "⌘L"))
                            .child(popover::kbd_hint(bt, "⌘T"))
                            .child(popover::kbd_hint(bt, "⌘R")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_style(TextStyle::Caption2)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper("Quick Launch")),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.0))
                            .children(shortcuts.into_iter().map(|(label, desc, target)| {
                                let url = target.to_string();
                                let hover_bg = bt.element_hover;
                                let hover_border = bt.border_strong;
                                div()
                                    .id(SharedString::from(format!("br-start-{pane_key}-{label}")))
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .px(px(14.0))
                                    .py(px(11.0))
                                    .rounded(px(BezelTheme::panel_radius()))
                                    .bg(bt.surface_card)
                                    .border_1()
                                    .border_color(bt.border)
                                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.navigate_in_window(url.clone(), window, cx);
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .font_family(font_mono.clone())
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(label),
                                            )
                                            .child(
                                                div()
                                                    .text_style(TextStyle::Caption)
                                                    .text_color(bt.text_muted)
                                                    .truncate()
                                                    .child(desc),
                                            ),
                                    )
                                    .child(
                                        bicons::icon(glyph::ChevronRight)
                                            .size(px(13.0))
                                            .text_color(bt.text_faint),
                                    )
                            })),
                    ),
            )
            .child(
                bt.group_box()
                    .w_full()
                    .child(
                        bt.card_row(true)
                            .px(px(14.0))
                            .py(px(12.0))
                            .flex_wrap()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .flex()
                                            .items_center()
                                            .gap(px(7.0))
                                            .child(status_dot(bt.success))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .whitespace_nowrap()
                                                    .text_style(TextStyle::Body)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(bt.text)
                                                    .child("Agent Control Bridge"),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_size(px(11.0))
                                                    .font_family(font_mono)
                                                    .text_color(bt.text_faint)
                                                    .truncate()
                                                    .child(self.bridge.endpoint_url.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_style(TextStyle::Caption)
                                            .text_color(bt.text_muted)
                                            .truncate()
                                            .child(
                                                last_action
                                                    .map(|a| {
                                                        format!(
                                                            "Last action: [{}] {}",
                                                            a.actor, a.summary
                                                        )
                                                    })
                                                    .unwrap_or_else(|| {
                                                        "Coding Agents can inspect DOM refs, follow links, and submit forms in real time."
                                                            .to_string()
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .flex_none()
                                    .child(
                                        bt.button("", ButtonStyle::Secondary, None)
                                            .id(("br-start-copy-api", pane_key))
                                            .h(px(26.0))
                                            .px(px(9.0))
                                            .gap(px(5.0))
                                            .text_size(px(11.5))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_agent_api(cx)
                                            }))
                                            .child(
                                                bicons::icon(glyph::Copy)
                                                    .size(px(12.0))
                                                    .text_color(bt.text_muted),
                                            )
                                            .child("Copy API"),
                                    )
                                    .child(
                                        bt.button("", ButtonStyle::Prominent, None)
                                            .id(("br-start-ask", pane_key))
                                            .h(px(26.0))
                                            .px(px(10.0))
                                            .gap(px(5.0))
                                            .text_size(px(11.5))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.ask_agent_to_control(cx);
                                            }))
                                            .child(
                                                bicons::icon(glyph::Sparkles)
                                                    .size(px(12.0))
                                                    .text_color(bt.on_solid),
                                            )
                                            .child("Ask Agent"),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_form_bar(
        &self,
        inputs: &[PageInputMeta],
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let selected_ref = self
            .active_form_ref
            .filter(|rid| inputs.iter().any(|i| i.ref_id == *rid))
            .or_else(|| inputs.first().map(|i| i.ref_id));
        let selected_meta = selected_ref
            .and_then(|rid| inputs.iter().find(|i| i.ref_id == rid))
            .or_else(|| inputs.first());

        let active_label = selected_meta
            .map(PageInputMeta::display_label)
            .unwrap_or_else(|| "Input".to_string());
        let active_param = selected_meta
            .map(|m| {
                if m.name.trim().is_empty() {
                    "q".to_string()
                } else {
                    m.name.clone()
                }
            })
            .unwrap_or_else(|| "q".to_string());

        div()
            .w_full()
            .mb(px(6.0))
            .p(px(10.0))
            .rounded(px(BezelTheme::panel_radius()))
            .bg(bt.surface_card)
            .border_1()
            .border_color(if self.form_input_focused {
                bt.border_strong
            } else {
                bt.border
            })
            .flex()
            .flex_col()
            .gap(px(8.0))
            .when(inputs.len() > 1, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(5.0))
                        .children(inputs.iter().map(|inp| {
                            let rid = inp.ref_id;
                            let val = inp.value.clone();
                            let is_active = selected_ref == Some(rid);
                            let hover_bg = bt.surface_raised_hover;
                            div()
                                .id(SharedString::from(format!(
                                    "br-form-pick-{pane_key}-{rid}"
                                )))
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(if is_active {
                                    bt.selection.opacity(0.28)
                                } else {
                                    bt.surface_raised
                                })
                                .border_1()
                                .border_color(if is_active {
                                    bt.border_strong
                                } else {
                                    bt.border_faint
                                })
                                .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
                                .cursor_pointer()
                                .font_family(font_mono.clone())
                                .text_size(px(10.5))
                                .text_color(if is_active { bt.text } else { bt.text_muted })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_form_input(rid, val.clone(), window, cx);
                                }))
                                .child(format!(
                                    "[{rid}] {}",
                                    truncate_chars(&inp.display_label(), 22)
                                ))
                        })),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border_faint)
                            .font_family(font_mono)
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .flex_none()
                            .child(format!(
                                "[{}] {}",
                                selected_ref.unwrap_or(1),
                                truncate_chars(&active_label, 18)
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(if self.form_input_focused {
                                bt.border_strong
                            } else {
                                bt.border
                            })
                            .flex()
                            .items_center()
                            .child(self.form_input.clone()),
                    )
                    .child(
                        bt.button("Submit", ButtonStyle::Prominent, None)
                            .id(("br-form-submit", pane_key))
                            .h(px(26.0))
                            .px(px(10.0))
                            .text_size(px(11.5))
                            .tooltip(move |window, cx| {
                                Tooltip::text(format!("Submit as GET ?{active_param}=…"), window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.submit_active_form_input(Some(window), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_block(
        &self,
        idx: usize,
        block: &BrowserBlock,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let accent_color = if bt.accent.s > 0.01 {
            bt.accent
        } else {
            bt.text
        };

        match block {
            BrowserBlock::Heading { level, text } => {
                let (sz, lh, pt, weight, color) = match level {
                    1 => (px(24.0), px(31.0), px(6.0), FontWeight::BOLD, bt.text),
                    2 => (px(19.0), px(25.0), px(12.0), FontWeight::BOLD, bt.text),
                    3 => (px(16.0), px(22.0), px(9.0), FontWeight::SEMIBOLD, bt.text),
                    4 => (px(14.5), px(20.0), px(7.0), FontWeight::SEMIBOLD, bt.text),
                    5 => (
                        px(13.0),
                        px(18.0),
                        px(5.0),
                        FontWeight::SEMIBOLD,
                        bt.text_muted,
                    ),
                    _ => (
                        px(12.0),
                        px(17.0),
                        px(4.0),
                        FontWeight::SEMIBOLD,
                        bt.text_faint,
                    ),
                };
                div()
                    .pt(pt)
                    .text_size(sz)
                    .line_height(lh)
                    .font_weight(weight)
                    .text_color(color)
                    .child(text.clone())
                    .into_any_element()
            }
            BrowserBlock::Paragraph { text } => div()
                .text_size(px(13.5))
                .line_height(px(22.0))
                .text_color(bt.text_muted)
                .child(text.clone())
                .into_any_element(),
            BrowserBlock::Blockquote { text } => div()
                .my(px(2.0))
                .pl(px(14.0))
                .pr(px(12.0))
                .py(px(8.0))
                .rounded_r(px(BezelTheme::control_radius()))
                .bg(bt.surface)
                .border_l_2()
                .border_color(bt.border_strong)
                .text_size(px(13.0))
                .line_height(px(20.5))
                .text_color(bt.text_muted)
                .child(text.clone())
                .into_any_element(),
            BrowserBlock::ListItem { text } => div()
                .flex()
                .items_start()
                .gap(px(9.0))
                .pl(px(6.0))
                .child(
                    div()
                        .mt(px(8.5))
                        .size(px(4.5))
                        .rounded_full()
                        .flex_none()
                        .bg(accent_color),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(13.5))
                        .line_height(px(21.0))
                        .text_color(bt.text)
                        .child(text.clone()),
                )
                .into_any_element(),
            BrowserBlock::Code { text } => CodeBlock::new(
                SharedString::from(format!("br-code-{pane_key}-{idx}")),
                text.clone(),
            )
            .into_any_element(),
            BrowserBlock::Link { ref_id, text, href } => {
                let rid = *ref_id;
                let hover_bg = bt.element_hover;
                div()
                    .id(SharedString::from(format!("br-link-{pane_key}-{idx}-{rid}")))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .hover(move |s| s.bg(hover_bg))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.click_ref_async(rid, Some(window), cx);
                    }))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_family(font_mono.clone())
                            .text_color(bt.text_faint)
                            .flex_none()
                            .child(format!("[{rid}]")),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(accent_color)
                            .truncate()
                            .child(text.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_family(font_mono)
                            .text_color(bt.text_faint)
                            .truncate()
                            .child(compact_href_label(href)),
                    )
                    .into_any_element()
            }
            BrowserBlock::InlineLinks { links } => {
                let hover_bg = bt.element_hover;
                let border_c = bt.border;
                let hover_border = bt.border_strong;
                div()
                    .mt(px(-4.0))
                    .mb(px(2.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(5.0))
                    .children(links.iter().enumerate().map(|(li, link)| {
                        let rid = link.ref_id;
                        div()
                            .id(SharedString::from(format!(
                                "br-ilink-{pane_key}-{idx}-{li}-{rid}"
                            )))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(border_c)
                            .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.click_ref_async(rid, Some(window), cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_family(font_mono.clone())
                                    .text_color(bt.text_faint)
                                    .child(format!("[{rid}]")),
                            )
                            .child(
                                div()
                                    .max_w(px(220.0))
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(accent_color)
                                    .truncate()
                                    .child(link.text.clone()),
                            )
                    }))
                    .into_any_element()
            }
            BrowserBlock::Input {
                ref_id,
                name,
                input_type,
                placeholder,
                value,
            } => {
                let rid = *ref_id;
                let current_val = value.clone();
                let is_selected = self.active_form_ref == Some(rid);
                let hover_bg = bt.element_hover;
                let label = if !value.is_empty() {
                    value.clone()
                } else if !placeholder.is_empty() {
                    placeholder.clone()
                } else if !name.is_empty() {
                    name.clone()
                } else {
                    input_type.clone()
                };
                div()
                    .id(SharedString::from(format!("br-input-{pane_key}-{idx}-{rid}")))
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(if is_selected {
                        bt.border_strong
                    } else {
                        bt.border
                    })
                    .hover(move |s| s.bg(hover_bg))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_form_input(rid, current_val.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .bg(bt.surface_raised)
                                    .border_1()
                                    .border_color(bt.border_faint)
                                    .font_family(font_mono)
                                    .text_size(px(10.0))
                                    .text_color(if is_selected { bt.text } else { bt.text_muted })
                                    .child(format!("[{rid}] {input_type}")),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(if value.is_empty() {
                                        bt.text_muted
                                    } else {
                                        bt.text
                                    })
                                    .truncate()
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(accent_color)
                            .flex_none()
                            .child(if is_selected { "Editing ↑" } else { "Edit" }),
                    )
                    .into_any_element()
            }
            BrowserBlock::Button { ref_id, label, .. } => {
                let rid = *ref_id;
                div()
                    .flex()
                    .items_center()
                    .child(
                        bt.button(
                            format!("[{rid}] {label}"),
                            ButtonStyle::Secondary,
                            None,
                        )
                        .id(SharedString::from(format!("br-btn-{pane_key}-{idx}-{rid}")))
                        .h(px(26.0))
                        .px(px(10.0))
                        .text_size(px(11.5))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.click_ref_async(rid, Some(window), cx);
                        })),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_bookmarks_bar(
        &self,
        bt: &BezelTheme,
        pane_key: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pinned: Vec<&BrowserBookmark> =
            self.bookmarks.iter().filter(|b| b.pinned_to_bar).collect();
        if !self.bookmarks_bar_visible(cx) {
            return None;
        }

        let hover_bg = bt.element_hover;

        let main_strip: AnyElement = if pinned.is_empty() {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(11.0))
                        .text_color(bt.text_faint)
                        .truncate()
                        .child("No pinned bookmarks yet — press ⌘D to bookmark a page"),
                )
                .child(
                    bt.button("Manage", ButtonStyle::Secondary, None)
                        .id(("br-bm-bar-manage-empty", pane_key))
                        .h(px(20.0))
                        .px(px(7.0))
                        .text_size(px(10.5))
                        .flex_none()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_side_panel(BrowserSidePanel::Bookmarks, window, cx);
                        })),
                )
                .into_any_element()
        } else {
            div()
                .id(("br-bm-bar-scroll", pane_key))
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_x_scroll()
                .track_scroll(&self.bookmarks_bar_scroll)
                .flex()
                .items_center()
                .gap(px(3.0))
                .children(pinned.into_iter().map(|bm| {
                    let bm_id = bm.id;
                    let url_click = bm.url.clone();
                    let url_mid = bm.url.clone();
                    let tip = SharedString::from(format!(
                        "{}\nClick to open · ⌘-click or middle-click for new tab",
                        bm.url
                    ));
                    let initial = bookmark_initial(&bm.title, &bm.url);
                    let dot_bg = bookmark_dot_color(&bm.url, &bm.title);
                    let title = bm.title.clone();

                    div()
                        .id(SharedString::from(format!("br-bm-pill-{pane_key}-{bm_id}")))
                        .flex_none()
                        .h(px(22.0))
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(hover_bg))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            if ev.modifiers().platform {
                                this.open_url_in_new_tab(url_click.clone(), window, cx);
                            } else {
                                this.navigate_in_window(url_click.clone(), window, cx);
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_url_in_new_tab(url_mid.clone(), window, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.open_bookmark_context_menu(bm_id, event.position, window, cx);
                            }),
                        )
                        .child(
                            div()
                                .size(px(14.0))
                                .rounded_full()
                                .flex_none()
                                .bg(dot_bg)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(8.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(gpui::white())
                                .child(initial),
                        )
                        .child(
                            div()
                                .max_w(px(140.0))
                                .text_size(px(11.5))
                                .text_color(bt.text)
                                .truncate()
                                .child(title),
                        )
                }))
                .into_any_element()
        };

        Some(
            div()
                .w_full()
                .h(px(28.0))
                .flex_none()
                .px(px(8.0))
                .bg(bt.surface)
                .border_b_1()
                .border_color(bt.border)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(main_strip)
                .child(
                    bt.ghost(("br-bm-bar-hide", pane_key))
                        .size(px(20.0))
                        .justify_center()
                        .flex_none()
                        .tooltip(|window, cx| {
                            Tooltip::text("Hide Bookmarks Bar (⌘⇧B)", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_bookmarks_bar(cx);
                        }))
                        .child(
                            bicons::icon(glyph::X)
                                .size(px(11.0))
                                .text_color(bt.text_faint),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_bookmarks_sidebar(
        &self,
        bt: &BezelTheme,
        pane_key: u64,
        active_url: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let folders = extract_bookmark_folders(&self.bookmarks);
        let active_filter = self.bookmark_folder_filter.as_deref().filter(|&f| {
            f == BOOKMARK_BAR_FILTER_KEY
                || folders.iter().any(|existing| existing.eq_ignore_ascii_case(f))
        });
        let (folder_arg, pinned_only) = match active_filter {
            Some(BOOKMARK_BAR_FILTER_KEY) => (None, true),
            Some(folder) => (Some(folder), false),
            None => (None, false),
        };
        let filtered = filter_bookmarks(
            &self.bookmarks,
            &self.bookmark_search_query,
            folder_arg,
            pinned_only,
        );
        let has_active_page = active_url != "about:meridian" && !active_url.trim().is_empty();
        let search_non_empty = !self.bookmark_search_query.trim().is_empty();
        let hover_bg = bt.element_hover;
        let hover_border = bt.border_strong;

        let header = div()
            .w_full()
            .h(px(34.0))
            .flex_none()
            .px(px(10.0))
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::Bookmark)
                            .size(px(13.0))
                            .text_color(bt.text_muted)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("Bookmarks"),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(bt.surface_raised)
                            .font_family(font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_muted)
                            .flex_none()
                            .child(format!("{}", self.bookmarks.len())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_none()
                    .child(
                        bt.button("", ButtonStyle::Secondary, None)
                            .id(("br-bm-add-page", pane_key))
                            .h(px(22.0))
                            .px(px(6.0))
                            .gap(px(3.0))
                            .text_size(px(10.5))
                            .when(!has_active_page, |el| el.opacity(0.4).cursor_default())
                            .tooltip(|window, cx| {
                                Tooltip::text("Bookmark current page (⌘D)", window, cx)
                            })
                            .when(has_active_page, |el| {
                                el.on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_or_edit_bookmark_for_active_page(window, cx);
                                }))
                            })
                            .child(
                                bicons::icon(glyph::Plus)
                                    .size(px(10.5))
                                    .text_color(bt.text_muted),
                            )
                            .child("Page"),
                    )
                    .child(
                        bt.button(
                            if self.bookmarks_bar_visible(cx) {
                                "Hide Bar"
                            } else {
                                "Show Bar"
                            },
                            ButtonStyle::Secondary,
                            None,
                        )
                        .id(("br-bm-toggle-bar", pane_key))
                        .h(px(22.0))
                        .px(px(6.0))
                        .text_size(px(10.5))
                        .tooltip(|window, cx| {
                            Tooltip::text("Toggle Bookmarks Bar (⌘⇧B)", window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_bookmarks_bar(cx);
                        })),
                    )
                    .child(
                        bt.ghost(("br-bm-close", pane_key))
                            .size(px(22.0))
                            .justify_center()
                            .tooltip(|window, cx| Tooltip::text("Close Bookmarks (Esc)", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_side_panel(cx);
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            );

        let chip_hover_bg = bt.surface_raised_hover;
        let make_chip = |id: SharedString,
                         label: String,
                         selected: bool,
                         next_filter: Option<String>,
                         cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(7.0))
                .py(px(2.5))
                .rounded_full()
                .bg(if selected {
                    bt.selection.opacity(0.28)
                } else {
                    bt.surface_raised
                })
                .border_1()
                .border_color(if selected {
                    bt.border_strong
                } else {
                    bt.border_faint
                })
                .when(!selected, |el| el.hover(move |s| s.bg(chip_hover_bg)))
                .cursor_pointer()
                .text_size(px(10.5))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if selected { bt.text } else { bt.text_muted })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bookmark_folder_filter = next_filter.clone();
                    cx.notify();
                }))
                .child(label)
        };

        let mut chips = Vec::with_capacity(2 + folders.len());
        chips.push(make_chip(
            SharedString::from(format!("br-bm-chip-all-{pane_key}")),
            "All".to_string(),
            active_filter.is_none(),
            None,
            cx,
        ));
        chips.push(make_chip(
            SharedString::from(format!("br-bm-chip-bar-{pane_key}")),
            "Bar".to_string(),
            active_filter == Some(BOOKMARK_BAR_FILTER_KEY),
            Some(BOOKMARK_BAR_FILTER_KEY.to_string()),
            cx,
        ));
        for (ix, folder) in folders.iter().enumerate() {
            let is_sel = active_filter.is_some_and(|f| f.eq_ignore_ascii_case(folder));
            chips.push(make_chip(
                SharedString::from(format!("br-bm-chip-fld-{pane_key}-{ix}")),
                folder.clone(),
                is_sel,
                Some(folder.clone()),
                cx,
            ));
        }

        let controls_strip = div()
            .w_full()
            .flex_none()
            .p(px(8.0))
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .flex_col()
            .gap(px(7.0))
            .child(
                div()
                    .w_full()
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(bt.border)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::Search)
                            .size(px(12.0))
                            .text_color(bt.text_faint)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.bookmark_search_input.clone()),
                    )
                    .when(search_non_empty, |el| {
                        el.child(
                            bt.ghost(("br-bm-search-clear", pane_key))
                                .size(px(18.0))
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_bookmark_search(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::X)
                                        .size(px(10.0))
                                        .text_color(bt.text_muted),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(chips),
            );

        let list_content = div()
            .id(("br-bm-panel-list", pane_key))
            .flex_1()
            .min_h_0()
            .w_full()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when(self.bookmarks.is_empty(), |el| {
                el.child(bt.empty_state(
                    glyph::Bookmark,
                    "No bookmarks yet",
                    "Press ⌘D or click the star in the address bar to save the current page.",
                ))
            })
            .when(!self.bookmarks.is_empty() && filtered.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .py(px(20.0))
                        .px(px(10.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(bt.text_muted)
                                .child("No matching bookmarks"),
                        )
                        .child(
                            bt.button("Reset filters", ButtonStyle::Secondary, None)
                                .id(("br-bm-reset-filters", pane_key))
                                .h(px(24.0))
                                .px(px(8.0))
                                .text_size(px(11.0))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.bookmark_folder_filter = None;
                                    this.clear_bookmark_search(cx);
                                })),
                        ),
                )
            })
            .children(filtered.into_iter().map(|bm| {
                let bm_id = bm.id;
                if self.editing_bookmark_id == Some(bm_id) {
                    return div()
                        .id(SharedString::from(format!("br-bm-edit-{pane_key}-{bm_id}")))
                        .flex_none()
                        .w_full()
                        .p(px(9.0))
                        .rounded(px(8.0))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border_strong)
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(bt.text_faint)
                                        .child("Title"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .child(self.bookmark_edit_title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(bt.text_faint)
                                        .child("URL"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .child(self.bookmark_edit_url.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(bt.text_faint)
                                        .child("Folder"),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(26.0))
                                        .px(px(8.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.input_bg)
                                        .border_1()
                                        .border_color(bt.border)
                                        .flex()
                                        .items_center()
                                        .child(self.bookmark_edit_folder.clone()),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .pt(px(2.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(bt.text_muted)
                                        .child("Show on Bookmarks Bar"),
                                )
                                .child(
                                    Switch::new(
                                        SharedString::from(format!(
                                            "br-bm-edit-pin-{pane_key}-{bm_id}"
                                        )),
                                        self.editing_bookmark_pinned,
                                    )
                                    .size(SwitchSize::Sm)
                                    .on_toggle(cx.listener(|this, _, _, cx| {
                                        this.editing_bookmark_pinned =
                                            !this.editing_bookmark_pinned;
                                        cx.notify();
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .pt(px(3.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    bt.ghost(SharedString::from(format!(
                                        "br-bm-edit-del-{pane_key}-{bm_id}"
                                    )))
                                    .h(px(24.0))
                                    .px(px(7.0))
                                    .text_size(px(11.0))
                                    .text_color(bt.danger)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_bookmark(bm_id, cx);
                                    }))
                                    .child("Remove"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            bt.button("Cancel", ButtonStyle::Secondary, None)
                                                .id(SharedString::from(format!(
                                                    "br-bm-edit-cancel-{pane_key}-{bm_id}"
                                                )))
                                                .h(px(24.0))
                                                .px(px(8.0))
                                                .text_size(px(11.0))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.cancel_editing_bookmark(Some(window), cx);
                                                })),
                                        )
                                        .child(
                                            bt.button("Save", ButtonStyle::Prominent, None)
                                                .id(SharedString::from(format!(
                                                    "br-bm-edit-save-{pane_key}-{bm_id}"
                                                )))
                                                .h(px(24.0))
                                                .px(px(9.0))
                                                .text_size(px(11.0))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.save_editing_bookmark(Some(window), cx);
                                                })),
                                        ),
                                ),
                        )
                        .into_any_element();
                }

                let initial = bookmark_initial(&bm.title, &bm.url);
                let dot_bg = bookmark_dot_color(&bm.url, &bm.title);
                let url_open = bm.url.clone();
                let url_new_tab = bm.url.clone();
                let host_label =
                    host_from_url(&bm.url).unwrap_or_else(|| compact_href_label(&bm.url));
                let folder_tag = (!bm.folder.trim().is_empty()).then(|| bm.folder.trim().to_string());
                let pinned = bm.pinned_to_bar;

                div()
                    .id(SharedString::from(format!("br-bm-row-{pane_key}-{bm_id}")))
                    .flex_none()
                    .w_full()
                    .px(px(8.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(bt.surface_card)
                    .border_1()
                    .border_color(bt.border_faint)
                    .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        if ev.modifiers().platform {
                            this.open_url_in_new_tab(url_open.clone(), window, cx);
                        } else {
                            this.navigate_in_window(url_open.clone(), window, cx);
                        }
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .size(px(18.0))
                                    .rounded_full()
                                    .flex_none()
                                    .bg(dot_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(gpui::white())
                                    .child(initial),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.5))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(bm.title.clone()),
                                            )
                                            .when(pinned, |el| {
                                                el.child(
                                                    bicons::icon(glyph::Pin)
                                                        .size(px(10.0))
                                                        .text_color(bt.text_faint)
                                                        .flex_none(),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .font_family(font_mono.clone())
                                                    .text_size(px(10.0))
                                                    .text_color(bt.text_faint)
                                                    .truncate()
                                                    .child(host_label),
                                            )
                                            .when_some(folder_tag, |el, fld| {
                                                el.child(
                                                    div()
                                                        .flex_none()
                                                        .px(px(4.5))
                                                        .py(px(0.5))
                                                        .rounded(px(4.0))
                                                        .bg(bt.surface_raised)
                                                        .text_size(px(9.5))
                                                        .text_color(bt.text_muted)
                                                        .child(fld),
                                                )
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .flex_none()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                bt.ghost(SharedString::from(format!(
                                    "br-bm-newtab-{pane_key}-{bm_id}"
                                )))
                                .size(px(22.0))
                                .justify_center()
                                .tooltip(|window, cx| Tooltip::text("Open in new tab", window, cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_url_in_new_tab(url_new_tab.clone(), window, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::ExternalLink)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                ),
                            )
                            .child(
                                bt.ghost(SharedString::from(format!(
                                    "br-bm-edit-btn-{pane_key}-{bm_id}"
                                )))
                                .size(px(22.0))
                                .justify_center()
                                .tooltip(|window, cx| Tooltip::text("Edit bookmark", window, cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.begin_edit_bookmark(bm_id, window, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Pencil)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                ),
                            )
                            .child(
                                bt.ghost(SharedString::from(format!(
                                    "br-bm-del-btn-{pane_key}-{bm_id}"
                                )))
                                .size(px(22.0))
                                .justify_center()
                                .tooltip(|window, cx| Tooltip::text("Delete bookmark", window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_bookmark(bm_id, cx);
                                }))
                                .child(
                                    bicons::icon(glyph::Trash)
                                        .size(px(11.0))
                                        .text_color(bt.text_muted),
                                ),
                            ),
                    )
                    .into_any_element()
            }));

        div()
            .id(("br-side-bookmarks", pane_key))
            .w(px(300.0))
            .flex_none()
            .h_full()
            .min_h_0()
            .bg(bt.surface)
            .border_l_1()
            .border_color(bt.border)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(controls_strip)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            format!("br-bm-panel-vp-{pane_key}"),
                            list_content,
                            Axis::Vertical,
                        )
                        .fill()
                        .track_scroll(&self.bookmarks_panel_scroll),
                    ),
            )
            .into_any_element()
    }

    fn render_op_login_card(
        &self,
        login: &OnePasswordLoginSummary,
        is_site_match: bool,
        bt: &BezelTheme,
        pane_key: u64,
        painter: Painter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let accent_color = if bt.accent.s > 0.01 {
            bt.accent
        } else {
            bt.solid
        };
        let is_this_busy = self.op_action_busy_id.as_deref() == Some(login.id.as_str());
        let any_busy = self.op_action_busy_id.is_some();

        let subtitle = if !login.username_hint.trim().is_empty() {
            login.username_hint.clone()
        } else {
            login
                .urls
                .first()
                .and_then(|u| host_from_url(u))
                .unwrap_or_else(|| "No username".to_string())
        };

        let id_autofill = login.id.clone();
        let id_user = login.id.clone();
        let hint_user = login.username_hint.clone();
        let id_pass = login.id.clone();
        let id_totp = login.id.clone();
        let card_key = login.id.clone();

        let autofill_style = if is_site_match {
            ButtonStyle::Prominent
        } else {
            ButtonStyle::Secondary
        };
        let autofill_fg = if is_site_match {
            bt.on_solid
        } else {
            bt.text
        };

        div()
            .id(SharedString::from(format!(
                "br-op-card-{pane_key}-{card_key}"
            )))
            .flex_none()
            .w_full()
            .p(px(9.0))
            .rounded(px(8.0))
            .bg(bt.surface_card)
            .border_1()
            .border_color(if is_site_match {
                accent_color.opacity(0.45)
            } else {
                bt.border
            })
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .truncate()
                            .child(if login.title.is_empty() {
                                "Untitled Login".to_string()
                            } else {
                                login.title.clone()
                            }),
                    )
                    .when(!login.vault_name.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .max_w(px(96.0))
                                .px(px(5.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(bt.surface_raised)
                                .border_1()
                                .border_color(bt.border_faint)
                                .font_family(font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(bt.text_muted)
                                .truncate()
                                .child(login.vault_name.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .font_family(font_mono)
                    .text_size(px(11.5))
                    .text_color(bt.text_muted)
                    .truncate()
                    .child(subtitle),
            )
            .child(
                div()
                    .w_full()
                    .pt(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        bt.button("", autofill_style, None)
                            .id(SharedString::from(format!(
                                "br-op-fill-{pane_key}-{card_key}"
                            )))
                            .flex_1()
                            .h(px(24.0))
                            .px(px(8.0))
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .when(any_busy && !is_this_busy, |el| {
                                el.opacity(0.45).cursor_default()
                            })
                            .tooltip(|window, cx| {
                                Tooltip::text(
                                    "Fetch from 1Password & autofill this page",
                                    window,
                                    cx,
                                )
                            })
                            .when(!any_busy, |el| {
                                el.on_click(cx.listener(move |this, _, _, cx| {
                                    this.autofill_op_login(id_autofill.clone(), cx);
                                }))
                            })
                            .child(if is_this_busy {
                                mini_gradient_spinner(
                                    format!("br-op-spin-{pane_key}-{card_key}"),
                                    2.0,
                                    painter,
                                    cx,
                                )
                                .into_any_element()
                            } else {
                                bicons::icon(glyph::KeyRound)
                                    .size(px(11.5))
                                    .text_color(autofill_fg)
                                    .into_any_element()
                            })
                            .child(if is_this_busy { "Filling…" } else { "Autofill" }),
                    )
                    .child(
                        bt.ghost(SharedString::from(format!(
                            "br-op-user-{pane_key}-{card_key}"
                        )))
                        .size(px(24.0))
                        .justify_center()
                        .flex_none()
                        .when(any_busy, |el| el.opacity(0.4).cursor_default())
                        .tooltip(|window, cx| Tooltip::text("Copy username", window, cx))
                        .when(!any_busy, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_op_username(id_user.clone(), hint_user.clone(), cx);
                            }))
                        })
                        .child(
                            bicons::icon(glyph::User)
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                        ),
                    )
                    .child(
                        bt.ghost(SharedString::from(format!(
                            "br-op-pass-{pane_key}-{card_key}"
                        )))
                        .size(px(24.0))
                        .justify_center()
                        .flex_none()
                        .when(any_busy, |el| el.opacity(0.4).cursor_default())
                        .tooltip(|window, cx| Tooltip::text("Copy password", window, cx))
                        .when(!any_busy, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_op_password(id_pass.clone(), cx);
                            }))
                        })
                        .child(
                            bicons::icon(glyph::KeyRound)
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                        ),
                    )
                    .child(
                        bt.ghost(SharedString::from(format!(
                            "br-op-otp-{pane_key}-{card_key}"
                        )))
                        .size(px(24.0))
                        .justify_center()
                        .flex_none()
                        .when(any_busy, |el| el.opacity(0.4).cursor_default())
                        .tooltip(|window, cx| Tooltip::text("Fill & copy 2FA code", window, cx))
                        .when(!any_busy, |el| {
                            el.on_click(cx.listener(move |this, _, _, cx| {
                                this.autofill_op_totp(id_totp.clone(), cx);
                            }))
                        })
                        .child(
                            bicons::icon(glyph::ShieldCheck)
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_onepassword_sidebar(
        &self,
        bt: &BezelTheme,
        pane_key: u64,
        active_url: &str,
        painter: Painter,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let (status_color, status_label) = if self.op_loading {
            (bt.accent, "Syncing")
        } else {
            match &self.op_status {
                Some(OnePasswordStatus::Ready { .. }) => (bt.success, "Ready"),
                Some(OnePasswordStatus::SignedOut(_)) => (bt.warning, "Locked"),
                Some(OnePasswordStatus::NotInstalled) => (bt.text_faint, "Setup"),
                None => (bt.text_faint, "Checking"),
            }
        };

        let header = div()
            .w_full()
            .h(px(34.0))
            .flex_none()
            .px(px(10.0))
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        bicons::icon(glyph::KeyRound)
                            .size(px(13.0))
                            .text_color(bt.text_muted)
                            .flex_none(),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bt.text)
                            .child("1Password"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(bt.surface_raised)
                            .border_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .child(if self.op_loading {
                                mini_gradient_spinner(
                                    format!("br-op-hdr-spin-{pane_key}"),
                                    1.8,
                                    painter,
                                    cx,
                                )
                                .into_any_element()
                            } else {
                                status_dot(status_color).into_any_element()
                            })
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(bt.text_muted)
                                    .child(status_label),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .flex_none()
                    .child(
                        bt.ghost(("br-op-refresh", pane_key))
                            .size(px(22.0))
                            .justify_center()
                            .when(self.op_loading, |el| el.opacity(0.45).cursor_default())
                            .tooltip(|window, cx| {
                                Tooltip::text("Refresh 1Password vault", window, cx)
                            })
                            .when(!self.op_loading, |el| {
                                el.on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_onepassword(cx);
                                }))
                            })
                            .child(
                                bicons::icon(glyph::RefreshCw)
                                    .size(px(11.5))
                                    .text_color(bt.text_muted),
                            ),
                    )
                    .child(
                        bt.ghost(("br-op-close", pane_key))
                            .size(px(22.0))
                            .justify_center()
                            .tooltip(|window, cx| {
                                Tooltip::text("Close 1Password (Esc)", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_side_panel(cx);
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            );

        let body_el: AnyElement = match &self.op_status {
            None => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .p(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(mini_gradient_spinner(
                    format!("br-op-init-spin-{pane_key}"),
                    2.8,
                    painter,
                    cx,
                ))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child("Connecting to 1Password…"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(bt.text_muted)
                        .child("Approve Touch ID if prompted by 1Password."),
                )
                .into_any_element(),
            Some(OnePasswordStatus::NotInstalled) => {
                let setup_content = div()
                    .id(("br-op-not-installed", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_col()
                            .gap(px(9.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        bicons::icon(glyph::KeyRound)
                                            .size(px(14.0))
                                            .text_color(bt.warning),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text)
                                            .child("1Password CLI (op) not found"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(px(17.0))
                                    .text_color(bt.text_muted)
                                    .child("Install the official 1Password CLI to search logins, autofill web forms, and fetch live 2FA codes."),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .px(px(9.0))
                                    .py(px(7.0))
                                    .rounded(px(BezelTheme::control_radius()))
                                    .bg(bt.input_bg)
                                    .border_1()
                                    .border_color(bt.border)
                                    .font_family(font_mono)
                                    .text_size(px(11.0))
                                    .text_color(bt.text)
                                    .child(OP_BREW_INSTALL_CMD),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bt.button("", ButtonStyle::Secondary, None)
                                            .id(("br-op-copy-brew", pane_key))
                                            .flex_1()
                                            .h(px(26.0))
                                            .px(px(8.0))
                                            .gap(px(5.0))
                                            .text_size(px(11.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    OP_BREW_INSTALL_CMD.to_string(),
                                                ));
                                                this.show_toast("Install command copied", cx);
                                            }))
                                            .child(
                                                bicons::icon(glyph::Copy)
                                                    .size(px(11.5))
                                                    .text_color(bt.text_muted),
                                            )
                                            .child("Copy Command"),
                                    )
                                    .child(
                                        bt.button("Check Again", ButtonStyle::Prominent, None)
                                            .id(("br-op-recheck-install", pane_key))
                                            .flex_1()
                                            .h(px(26.0))
                                            .px(px(8.0))
                                            .text_size(px(11.0))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.refresh_onepassword(cx);
                                            })),
                                    ),
                            ),
                    );
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            format!("br-op-setup-vp-{pane_key}"),
                            setup_content,
                            Axis::Vertical,
                        )
                        .fill()
                        .track_scroll(&self.op_panel_scroll),
                    )
                    .into_any_element()
            }
            Some(OnePasswordStatus::SignedOut(err)) => {
                let err_preview = truncate_chars(err, 220);
                let locked_content = div()
                    .id(("br-op-signed-out", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(8.0))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_col()
                            .gap(px(9.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(
                                        bicons::icon(glyph::Lock)
                                            .size(px(14.0))
                                            .text_color(bt.warning),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text)
                                            .child("Unlock 1Password CLI"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .line_height(px(17.0))
                                    .text_color(bt.text_muted)
                                    .child("Open 1Password Desktop App → Settings → Developer → Integrate with 1Password CLI for instant Touch ID unlock."),
                            )
                            .when(!err_preview.is_empty(), |el| {
                                el.child(
                                    div()
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(6.0))
                                        .rounded(px(BezelTheme::control_radius()))
                                        .bg(bt.warning.opacity(0.10))
                                        .border_1()
                                        .border_color(bt.warning.opacity(0.30))
                                        .font_family(font_mono)
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .child(err_preview),
                                )
                            })
                            .child(
                                bt.button("", ButtonStyle::Prominent, None)
                                    .id(("br-op-unlock-btn", pane_key))
                                    .w_full()
                                    .h(px(28.0))
                                    .px(px(10.0))
                                    .gap(px(6.0))
                                    .text_size(px(11.5))
                                    .when(self.op_loading, |el| el.opacity(0.6).cursor_default())
                                    .when(!self.op_loading, |el| {
                                        el.on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_onepassword(cx);
                                        }))
                                    })
                                    .child(if self.op_loading {
                                        mini_gradient_spinner(
                                            format!("br-op-unlock-spin-{pane_key}"),
                                            2.0,
                                            painter,
                                            cx,
                                        )
                                        .into_any_element()
                                    } else {
                                        bicons::icon(glyph::LockOpen)
                                            .size(px(12.0))
                                            .text_color(bt.on_solid)
                                            .into_any_element()
                                    })
                                    .child(if self.op_loading {
                                        "Checking…"
                                    } else {
                                        "Unlock / Check Again"
                                    }),
                            ),
                    );
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        scroll::Viewport::new(
                            format!("br-op-locked-vp-{pane_key}"),
                            locked_content,
                            Axis::Vertical,
                        )
                        .fill()
                        .track_scroll(&self.op_panel_scroll),
                    )
                    .into_any_element()
            }
            Some(OnePasswordStatus::Ready {
                account_email,
                account_url,
            }) => {
                let account_label = if !account_email.is_empty() {
                    account_email.clone()
                } else {
                    account_url.clone()
                };
                let (matched, others) = partition_and_filter_logins(
                    &self.op_logins,
                    active_url,
                    &self.op_search_query,
                );
                let current_host = host_from_url(active_url);
                let search_non_empty = !self.op_search_query.trim().is_empty();

                let account_strip = div()
                    .w_full()
                    .flex_none()
                    .px(px(10.0))
                    .py(px(5.0))
                    .bg(bt.surface_raised.opacity(0.45))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(10.5))
                            .text_color(bt.text_muted)
                            .truncate()
                            .child(account_label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(font_mono.clone())
                            .text_size(px(10.0))
                            .text_color(bt.text_faint)
                            .child(format!("{} logins", self.op_logins.len())),
                    );

                let search_strip = div()
                    .w_full()
                    .flex_none()
                    .p(px(8.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .child(
                        div()
                            .w_full()
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(glyph::Search)
                                    .size(px(12.0))
                                    .text_color(bt.text_faint)
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.op_search_input.clone()),
                            )
                            .when(search_non_empty, |el| {
                                el.child(
                                    bt.ghost(("br-op-search-clear", pane_key))
                                        .size(px(18.0))
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_op_search(cx);
                                        }))
                                        .child(
                                            bicons::icon(glyph::X)
                                                .size(px(10.0))
                                                .text_color(bt.text_muted),
                                        ),
                                )
                            }),
                    );

                let matched_cards: Vec<AnyElement> = matched
                    .iter()
                    .map(|l| self.render_op_login_card(l, true, bt, pane_key, painter, cx))
                    .collect();
                let other_cards: Vec<AnyElement> = others
                    .iter()
                    .map(|l| self.render_op_login_card(l, false, bt, pane_key, painter, cx))
                    .collect();
                let matched_count = matched_cards.len();
                let other_count = other_cards.len();

                let op_list_content = div()
                    .id(("br-op-panel-list", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .p(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .when(matched_count > 0, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(2.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_style(TextStyle::Caption2)
                                                .text_color(bt.text_muted)
                                                .flex_none()
                                                .child(popover::tracked_upper(
                                                    "Matching This Site",
                                                )),
                                        )
                                        .when_some(current_host.clone(), |hdr, host| {
                                            hdr.child(
                                                div()
                                                    .min_w_0()
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .bg(bt.surface_raised)
                                                    .font_family(font_mono.clone())
                                                    .text_size(px(9.5))
                                                    .text_color(bt.text_muted)
                                                    .truncate()
                                                    .child(host),
                                            )
                                        }),
                                )
                                .children(matched_cards),
                        )
                    })
                    .when(other_count > 0, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(2.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_style(TextStyle::Caption2)
                                                .text_color(bt.text_faint)
                                                .child(popover::tracked_upper("All Logins")),
                                        )
                                        .child(
                                            div()
                                                .font_family(font_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(bt.text_faint)
                                                .child(format!("{other_count}")),
                                        ),
                                )
                                .children(other_cards),
                        )
                    })
                    .when(matched_count == 0 && other_count == 0, |el| {
                        el.child(if self.op_logins.is_empty() {
                            bt.empty_state(
                                glyph::KeyRound,
                                "No logins found",
                                "No Login items were returned by your 1Password CLI session.",
                            )
                            .into_any_element()
                        } else {
                            div()
                                .w_full()
                                .py(px(20.0))
                                .px(px(10.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text_muted)
                                        .child("No matching logins"),
                                )
                                .child(
                                    bt.button("Clear search", ButtonStyle::Secondary, None)
                                        .id(("br-op-empty-clear", pane_key))
                                        .h(px(24.0))
                                        .px(px(8.0))
                                        .text_size(px(11.0))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_op_search(cx);
                                        })),
                                )
                                .into_any_element()
                        })
                    });

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(account_strip)
                    .when_some(self.op_error.clone(), |el, err_msg| {
                        el.child(
                            div()
                                .flex_none()
                                .w_full()
                                .px(px(10.0))
                                .py(px(6.0))
                                .bg(bt.danger.opacity(0.12))
                                .border_b_1()
                                .border_color(bt.danger.opacity(0.30))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .text_size(px(10.5))
                                        .text_color(bt.danger)
                                        .truncate()
                                        .child(err_msg),
                                )
                                .child(
                                    bt.ghost(("br-op-err-dismiss", pane_key))
                                        .size(px(18.0))
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.op_error = None;
                                            cx.notify();
                                        }))
                                        .child(
                                            bicons::icon(glyph::X)
                                                .size(px(10.0))
                                                .text_color(bt.danger),
                                        ),
                                ),
                        )
                    })
                    .child(search_strip)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(
                                scroll::Viewport::new(
                                    format!("br-op-panel-vp-{pane_key}"),
                                    op_list_content,
                                    Axis::Vertical,
                                )
                                .fill()
                                .track_scroll(&self.op_panel_scroll),
                            ),
                    )
                    .into_any_element()
            }
        };

        div()
            .id(("br-side-op", pane_key))
            .w(px(320.0))
            .flex_none()
            .h_full()
            .min_h_0()
            .bg(bt.surface)
            .border_l_1()
            .border_color(bt.border)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(body_el)
            .into_any_element()
    }
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.url_input_focused = self.url_input.read(cx).focus_handle(cx).is_focused(window);
        self.form_input_focused = self.form_input.read(cx).focus_handle(cx).is_focused(window);
        self.refs_filter_focused = self
            .refs_filter_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        self.side_input_focused = self
            .bookmark_search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self
                .bookmark_edit_title
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .bookmark_edit_url
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .bookmark_edit_folder
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .op_search_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);

        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let font_mono = ui_font_mono(&bt);
        let painter = Painter::of(cx);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let is_pane_focused = self.focus_handle.is_focused(window)
            || self.url_input_focused
            || self.form_input_focused
            || self.refs_filter_focused
            || self.side_input_focused;

        let active_tab = self.snapshot.active_tab().cloned();
        let active_tab_id = self.snapshot.active_tab_id;
        let can_go_back = active_tab
            .as_ref()
            .is_some_and(term_core::BrowserTab::can_go_back);
        let can_go_forward = active_tab
            .as_ref()
            .is_some_and(term_core::BrowserTab::can_go_forward);
        let is_loading = active_tab.as_ref().is_some_and(|t| t.loading);
        let active_url = active_tab
            .as_ref()
            .map(|t| t.url.clone())
            .unwrap_or_else(|| "about:meridian".to_string());
        let has_external_http_url = is_safe_http_url(&active_url);
        let ref_count = active_tab.as_ref().map(|t| t.interactive.len()).unwrap_or(0);
        let accent_color = if bt.accent.s > 0.01 {
            bt.accent
        } else {
            bt.solid
        };

        // Bar 1 (34px): Native Bezel horizontal tab bar (`Close::OnHover`, middle-click close,
        // right-click ContextMenu, loading spinner) + '+' + Bezel segmented mode picker + Open Ext + Ask Agent
        let tab_strip = tabs::bar(("br-tab-strip", pane_key))
            .track_scroll(&self.tab_scroll_handle)
            .children(self.snapshot.tabs.iter().map(|tab| {
                let tid = tab.id;
                let tkey_pair = tid.as_u64_pair();
                let tkey = tkey_pair.0;
                let active = tid == active_tab_id;
                let tab_key = SharedString::from(format!("br-tab-{pane_key}-{tkey}"));
                let state = if active {
                    if is_pane_focused {
                        tabs::State::Focused
                    } else {
                        tabs::State::Front
                    }
                } else {
                    tabs::State::Resting
                };
                let short_title = truncate_chars(&tab.title, 24);
                let tip_url = SharedString::from(tab.url.clone());

                let close_btn = tabs::close(&bt, tab_key.clone(), tabs::Close::OnHover)
                    .tooltip(|window, cx| Tooltip::text("Close Tab (⌘W)", window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_tab_by_key(tkey_pair, Some(window), cx);
                    }));

                let label = if tab.loading {
                    let spinner = mini_gradient_spinner(
                        format!("br-tab-spin-{pane_key}-{tkey}"),
                        2.2,
                        painter,
                        cx,
                    );
                    tabs::Label::new(short_title)
                        .with_lead(spinner)
                        .with_close(close_btn)
                } else {
                    tabs::Label::new(short_title)
                        .with_icon(glyph::Globe)
                        .with_close(close_btn)
                };

                tabs::tab(&bt, tab_key, label, state)
                    .tooltip(move |window, cx| Tooltip::text(tip_url.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab_by_key(tkey_pair, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab_by_key(tkey_pair, Some(window), cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_tab_context_menu(tkey_pair, event.position, window, cx);
                        }),
                    )
            }));

        let compact = self.compact_toolbar;
        let refs_label = if ref_count > 0 && !compact {
            format!("Refs ({ref_count})")
        } else {
            "Refs".to_string()
        };
        let mut mode_picker = Some(bt.segmented(
            ("br-mode-seg", pane_key),
            [
                SharedString::from("Web"),
                SharedString::from(refs_label),
                SharedString::from("Source"),
            ],
            self.mode.index(),
            cx.listener(|this, ix: &usize, _, cx| {
                this.set_render_mode(BrowserRenderMode::from_index(*ix), cx);
            }),
        ));

        let external_btn = bt
            .ghost(("br-open-ext", pane_key))
            .size(px(24.0))
            .justify_center()
            .when(!has_external_http_url, |el| {
                el.opacity(0.35).cursor_default()
            })
            .tooltip(|window, cx| Tooltip::text("Open URL in system browser", window, cx))
            .when(has_external_http_url, |el| {
                el.on_click(cx.listener(|this, _, _, _| this.open_in_system_browser()))
            })
            .child(
                bicons::icon(glyph::ExternalLink)
                    .size(px(12.5))
                    .text_color(bt.text_muted),
            );

        let tab_mode_bar = div()
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .overflow_hidden()
            .px(px(8.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(tab_strip)
                    .child(
                        bt.ghost(("br-new-tab", pane_key))
                            .size(px(22.0))
                            .justify_center()
                            .flex_none()
                            .tooltip(|window, cx| Tooltip::text("New Tab (⌘T)", window, cx))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_tab(window, cx);
                            }))
                            .child(
                                bicons::icon(glyph::Plus)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_none()
                    .when(!compact, |el| el.children(mode_picker.take()))
                    .child(external_btn)
                    .child(
                        bt.button("", ButtonStyle::Prominent, None)
                            .id(("br-ask-agent", pane_key))
                            .h(px(24.0))
                            .px(px(8.0))
                            .gap(px(4.0))
                            .text_size(px(11.5))
                            .tooltip(|window, cx| {
                                Tooltip::text(
                                    "Ask Coding Agent to inspect or control this tab",
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_overlays(cx);
                                this.ask_agent_to_control(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(12.0))
                                    .text_color(bt.on_solid),
                            )
                            .child("Agent"),
                    ),
            );

        // Bar 2 (36px): Navigation control_group (Back/Forward/Reload), Omnibox pill, inline toast, Agent Bridge popover trigger
        let nav_group = bt
            .control_group()
            .items_center()
            .self_center()
            .flex_none()
            .child(
                bt.ghost(("br-back", pane_key))
                    .size(px(24.0))
                    .justify_center()
                    .when(!can_go_back, |el| el.opacity(0.32).cursor_default())
                    .tooltip(|window, cx| Tooltip::text("Back (⌘[)", window, cx))
                    .when(can_go_back, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| this.go_back_async(cx)))
                    })
                    .child(
                        bicons::icon(glyph::ChevronLeft)
                            .size(px(13.0))
                            .text_color(bt.text_muted),
                    ),
            )
            .child(
                bt.ghost(("br-fwd", pane_key))
                    .size(px(24.0))
                    .justify_center()
                    .when(!can_go_forward, |el| el.opacity(0.32).cursor_default())
                    .tooltip(|window, cx| Tooltip::text("Forward (⌘])", window, cx))
                    .when(can_go_forward, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| this.go_forward_async(cx)))
                    })
                    .child(
                        bicons::icon(glyph::ChevronRight)
                            .size(px(13.0))
                            .text_color(bt.text_muted),
                    ),
            )
            .child(
                bt.ghost(("br-reload", pane_key))
                    .size(px(24.0))
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::text("Reload (⌘R)", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.reload_async(Some(window), cx);
                    }))
                    .child(
                        bicons::icon(glyph::RefreshCw)
                            .size(px(12.0))
                            .text_color(bt.text_muted),
                    ),
            );

        let status_code = active_tab
            .as_ref()
            .filter(|t| is_safe_http_url(&t.url))
            .and_then(|t| t.status_code);

        let agent_popover_open = self.agent_popover.is_open();
        let agent_popover_showing = self.agent_popover.get().is_some();
        let bridge_trigger_btn = popover::trigger_press(
            bt.ghost(("br-bridge-trigger", pane_key))
                .size(px(26.0))
                .justify_center()
                .when(agent_popover_open, |el| el.bg(bt.element_active))
                .tooltip(|window, cx| {
                    Tooltip::text("Agent Control Bridge endpoint & actions", window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_agent_popover(window, cx);
                }))
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            bicons::icon(glyph::Plug)
                                .size(px(13.0))
                                .text_color(if agent_popover_open {
                                    bt.text
                                } else {
                                    bt.text_muted
                                }),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(-2.0))
                                .right(px(-3.0))
                                .size(px(5.0))
                                .rounded_full()
                                .bg(bt.success),
                        ),
                ),
            |v| &mut v.agent_popover,
            cx,
        );
        let agent_automating_now = self.agent_control_until_ms > now_unix_ms();
        let agent_status_pill = agent_automating_now.then(|| {
            let violet: Hsla = hsla(252.0 / 360.0, 0.85, 0.68, 1.0);
            let label = if self.agent_control_label.is_empty() {
                "Emu active".to_string()
            } else {
                format!("Emu · {}", self.agent_control_label)
            };
            div()
                .id(("br-agent-haze-pill", pane_key))
                .h(px(22.0))
                .px(px(8.0))
                .rounded_full()
                .bg(violet.opacity(0.14))
                .border_1()
                .border_color(violet.opacity(0.42))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |s| s.bg(violet.opacity(0.22)))
                .tooltip(|window, cx| {
                    Tooltip::text(
                        "Emu is automating this tab in the background — click to take over",
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.dismiss_agent_haze(cx);
                }))
                .child(div().size(px(6.0)).rounded_full().bg(violet))
                .when(!compact, |el| {
                    el.child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(label),
                    )
                })
        });
        let bridge_trigger = div()
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .when_some(agent_status_pill, |el, pill| el.child(pill))
            .child(bridge_trigger_btn)
            .when(agent_popover_showing, |el| {
                el.child(self.render_agent_bridge_popover(&bt, pane_key, cx))
            });

        let can_bookmark_page =
            active_url != "about:meridian" && !active_url.trim().is_empty();
        let is_page_bookmarked =
            can_bookmark_page && find_bookmark_by_url(&self.bookmarks, &active_url).is_some();
        let bookmark_star_amber = hsla(38.0 / 360.0, 0.92, 0.50, 1.0);
        let bookmarks_panel_open = self.side_panel == BrowserSidePanel::Bookmarks;
        let op_panel_open = self.side_panel == BrowserSidePanel::OnePassword;
        let op_site_match_count = if self.op_logins.is_empty() || !can_bookmark_page {
            0
        } else {
            self.op_logins
                .iter()
                .filter(|login| score_login_for_url(login, &active_url) > 0)
                .count()
        };

        let star_bookmark_btn = bt
            .ghost(("br-star-bookmark", pane_key))
            .size(px(20.0))
            .justify_center()
            .flex_none()
            .when(!can_bookmark_page, |el| el.opacity(0.32).cursor_default())
            .tooltip(move |window, cx| {
                Tooltip::text(
                    if is_page_bookmarked {
                        "Edit bookmark (⌘D)"
                    } else {
                        "Bookmark this page (⌘D)"
                    },
                    window,
                    cx,
                )
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .when(can_bookmark_page, |el| {
                el.on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_or_edit_bookmark_for_active_page(window, cx);
                }))
            })
            .child(bicons::icon(glyph::Star).size(px(12.5)).text_color(
                if is_page_bookmarked {
                    bookmark_star_amber
                } else {
                    bt.text_faint
                },
            ));

        let bookmarks_panel_btn = bt
            .ghost(("br-bookmarks-toggle", pane_key))
            .size(px(26.0))
            .justify_center()
            .flex_none()
            .when(bookmarks_panel_open, |el| el.bg(bt.element_active))
            .tooltip(|window, cx| {
                Tooltip::text("Bookmarks Manager · ⌘⇧B toggles bar", window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_side_panel(BrowserSidePanel::Bookmarks, window, cx);
            }))
            .child(
                bicons::icon(glyph::Bookmark)
                    .size(px(13.0))
                    .text_color(if bookmarks_panel_open {
                        bt.text
                    } else {
                        bt.text_muted
                    }),
            );

        let op_badge_text = if op_site_match_count > 9 {
            "9+".to_string()
        } else {
            op_site_match_count.to_string()
        };
        let onepassword_btn = bt
            .ghost(("br-op-toggle", pane_key))
            .h(px(26.0))
            .when(compact || op_site_match_count == 0, |el| el.w(px(26.0)))
            .when(!compact && op_site_match_count > 0, |el| {
                el.px(px(6.0)).gap(px(4.0))
            })
            .justify_center()
            .flex_none()
            .when(op_panel_open, |el| el.bg(bt.element_active))
            .tooltip(move |window, cx| {
                let tip = if op_site_match_count > 0 {
                    format!(
                        "1Password Autofill & Vault (⌘\\) · {op_site_match_count} match{} for this site",
                        if op_site_match_count == 1 { "" } else { "es" }
                    )
                } else {
                    "1Password Autofill & Vault (⌘\\)".to_string()
                };
                Tooltip::text(tip, window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                this.toggle_side_panel(BrowserSidePanel::OnePassword, window, cx);
            }))
            .child(
                bicons::icon(glyph::KeyRound)
                    .size(px(13.0))
                    .text_color(if op_panel_open {
                        bt.text
                    } else if op_site_match_count > 0 {
                        bt.success
                    } else {
                        bt.text_muted
                    }),
            )
            .when(!compact && op_site_match_count > 0, |el| {
                el.child(
                    div()
                        .min_w(px(14.0))
                        .h(px(14.0))
                        .px(px(3.5))
                        .rounded_full()
                        .bg(bt.success.opacity(0.20))
                        .border_1()
                        .border_color(bt.success.opacity(0.45))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(font_mono.clone())
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.success)
                        .child(op_badge_text),
                )
            });

        let progress_fraction = if is_native_webview_supported() {
            self.active_progress.clamp(0.08, 1.0) as f32
        } else {
            0.62
        };

        // Move the picker and panel toggles together so neither tabs nor the URL
        // field have to compete with them in a narrow split.
        let mut panel_buttons = Some([bookmarks_panel_btn, onepassword_btn]);
        let compact_mode_bar = mode_picker.map(|picker| {
            div()
                .w_full()
                .h(px(34.0))
                .flex_none()
                .px(px(3.0))
                .bg(bt.surface)
                .flex()
                .items_center()
                .justify_between()
                .child(picker)
                .children(panel_buttons.take().into_iter().flatten())
        });

        let omnibox_bar = div()
            .relative()
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .overflow_hidden()
            .px(px(8.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(nav_group)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.0))
                    .pl(px(10.0))
                    .pr(px(5.0))
                    .rounded_full()
                    .bg(bt.input_bg)
                    .border_1()
                    .border_color(if self.url_input_focused {
                        bt.border_strong
                    } else {
                        bt.border
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            focus_parent_window_view(window);
                            if !this.url_input_focused {
                                this.url_input.update(cx, |inp, cx| {
                                    inp.focus(window, cx);
                                    inp.select_all_text(cx);
                                });
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(if is_loading {
                        mini_gradient_spinner(format!("br-omni-spin-{pane_key}"), 2.2, painter, cx)
                            .into_any_element()
                    } else {
                        bicons::icon(glyph::Globe)
                            .size(px(12.0))
                            .text_color(bt.text_faint)
                            .into_any_element()
                    })
                    .child(div().flex_1().min_w_0().h_full().child(self.url_input.clone()))
                    // Inline non-jumping toast pill cleanly anchored inside the right side of the
                    // URL pill (never shifts omnibox layout and never occluded by native WKWebView)
                    .when_some(self.toast.clone(), |el, msg| {
                        el.child(
                            div()
                                .flex_none()
                                .max_w(px(230.0))
                                .h(px(20.0))
                                .px(px(7.0))
                                .rounded_full()
                                .bg(bt.success.opacity(0.14))
                                .border_1()
                                .border_color(bt.success.opacity(0.35))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .overflow_hidden()
                                .child(
                                    bicons::icon(glyph::Check)
                                        .size(px(10.5))
                                        .text_color(bt.success)
                                        .flex_none(),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .truncate()
                                        .child(msg),
                                ),
                        )
                    })
                    .when_some(status_code.filter(|_| !compact), |el, code| {
                        let color = if (200..300).contains(&code) {
                            bt.success
                        } else if code >= 400 {
                            bt.danger
                        } else {
                            bt.warning
                        };
                        el.child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded_full()
                                .bg(color.opacity(0.14))
                                .font_family(font_mono.clone())
                                .text_size(px(10.0))
                                .text_color(color)
                                .flex_none()
                                .child(format!("{code}")),
                        )
                    })
                    .child(star_bookmark_btn),
            )
            .children(panel_buttons.into_iter().flatten())
            .child(bridge_trigger)
            .when(is_loading, |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(bt.surface_raised)
                        .child(div().w(relative(progress_fraction)).h_full().bg(accent_color)),
                )
            });

        let bookmarks_bar = self.render_bookmarks_bar(&bt, pane_key, cx);

        let is_start_page = active_tab
            .as_ref()
            .is_none_or(|t| t.url == "about:meridian");
        let has_error = active_tab.as_ref().is_some_and(|t| t.error.is_some());
        let overlay_active = self.agent_popover.get().is_some() || self.context_menu.showing(&());
        let should_show_native_webview = is_native_webview_supported()
            && self.host_visible.get()
            && self.mode == BrowserRenderMode::Web
            && !is_start_page
            && !has_error
            && !overlay_active;

        if !should_show_native_webview {
            self.hide_all_webviews();
        }

        let vp_id = format!("br-vp-{pane_key}-{active_tab_id}-{}", self.mode.key());
        let scroll_content_id = SharedString::from(format!(
            "br-scroll-body-{pane_key}-{active_tab_id}-{}",
            self.mode.key()
        ));

        let body: AnyElement = if let Some(tab) = active_tab {
            if let Some(err) = &tab.error {
                let can_open_ext = is_safe_http_url(&tab.url);
                let err_content = div()
                    .id(scroll_content_id)
                    .w_full()
                    .px(px(24.0))
                    .py(px(28.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(560.0))
                            .mx_auto()
                            .p(px(18.0))
                            .rounded(px(BezelTheme::panel_radius()))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .size(px(30.0))
                                            .rounded(px(BezelTheme::control_radius()))
                                            .bg(bt.danger.opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                bicons::icon(glyph::TriangleAlert)
                                                    .size(px(15.0))
                                                    .text_color(bt.danger),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_style(TextStyle::Title)
                                                    .text_color(bt.text)
                                                    .child("Could not load page"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_family(font_mono.clone())
                                                    .text_color(bt.text_muted)
                                                    .truncate()
                                                    .child(tab.url.clone()),
                                            ),
                                    ),
                            )
                            .child(bt.error_strip(err.clone()).mt(px(0.0)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        bt.button("", ButtonStyle::Prominent, None)
                                            .id(("br-err-retry", pane_key))
                                            .h(px(28.0))
                                            .px(px(11.0))
                                            .gap(px(6.0))
                                            .text_size(px(12.0))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reload_async(Some(window), cx);
                                            }))
                                            .child(
                                                bicons::icon(glyph::RefreshCw)
                                                    .size(px(12.5))
                                                    .text_color(bt.on_solid),
                                            )
                                            .child("Retry"),
                                    )
                                    .child(
                                        bt.button("", ButtonStyle::Secondary, None)
                                            .id(("br-err-ext", pane_key))
                                            .h(px(28.0))
                                            .px(px(11.0))
                                            .gap(px(6.0))
                                            .text_size(px(12.0))
                                            .when(!can_open_ext, |el| {
                                                el.opacity(0.4).cursor_default()
                                            })
                                            .when(can_open_ext, |el| {
                                                el.on_click(cx.listener(|this, _, _, _| {
                                                    this.open_in_system_browser();
                                                }))
                                            })
                                            .child(
                                                bicons::icon(glyph::ExternalLink)
                                                    .size(px(12.5))
                                                    .text_color(bt.text_muted),
                                            )
                                            .child("Open in System Browser"),
                                    ),
                            ),
                    );
                scroll::Viewport::new(vp_id, err_content, Axis::Vertical)
                    .fill()
                    .track_scroll(&self.body_scroll)
                    .into_any_element()
            } else {
                match self.mode {
                    BrowserRenderMode::Web => {
                        if tab.url == "about:meridian" {
                            let start_content = div()
                                .id(scroll_content_id)
                                .w_full()
                                .child(self.render_start_page(&bt, cx));
                            scroll::Viewport::new(vp_id, start_content, Axis::Vertical)
                                .fill()
                                .track_scroll(&self.body_scroll)
                                .into_any_element()
                        } else if is_native_webview_supported() {
                            let webviews_ref = Rc::clone(&self.webviews);
                            let pending_ref = Rc::clone(&self.pending_loads);
                            let host_vis_ref = Rc::clone(&self.host_visible);
                            let bridge_ref = Arc::clone(&self.bridge);
                            let active_key = active_tab_id.as_u64_pair();
                            let target_url = tab.url.clone();
                            let allow_paint_webview = should_show_native_webview;

                            div()
                                .flex_1()
                                .w_full()
                                .min_h_0()
                                .bg(bt.bg)
                                .child(
                                    canvas(
                                        |_, _, _| {},
                                        move |bounds, _, window, _| {
                                            let mut map = webviews_ref.borrow_mut();
                                            if !allow_paint_webview
                                                || !host_vis_ref.get()
                                                || f32::from(bounds.size.width) < 4.0
                                                || f32::from(bounds.size.height) < 4.0
                                            {
                                                for wv in map.values_mut() {
                                                    wv.set_visible(false);
                                                }
                                                return;
                                            }
                                            for (key, wv) in map.iter_mut() {
                                                if *key != active_key {
                                                    wv.set_visible(false);
                                                }
                                            }
                                            let queued_url =
                                                pending_ref.borrow_mut().remove(&active_key);
                                            let newly_attached = !map.contains_key(&active_key);
                                            if newly_attached
                                                && let Some(wv) = NativeWebView::attach(window)
                                            {
                                                map.insert(active_key, wv);
                                            }
                                            if let Some(wv) = map.get_mut(&active_key) {
                                                wv.set_frame(bounds, window);
                                                if let Some(url) = queued_url {
                                                    if !wv.load_url(&url) {
                                                        bridge_ref.set_tab_error(
                                                            active_tab_id,
                                                            format!("Invalid URL: {url}"),
                                                        );
                                                        wv.set_visible(false);
                                                        return;
                                                    }
                                                } else if newly_attached
                                                    && target_url != "about:meridian"
                                                    && !target_url.trim().is_empty()
                                                    && !wv.load_url(&target_url)
                                                {
                                                    bridge_ref.set_tab_error(
                                                        active_tab_id,
                                                        format!("Invalid URL: {target_url}"),
                                                    );
                                                    wv.set_visible(false);
                                                    return;
                                                }
                                                wv.set_visible(true);
                                            }
                                        },
                                    )
                                    .size_full(),
                                )
                                .into_any_element()
                        } else {
                            let page_inputs = collect_page_inputs(&tab.blocks);
                            let has_inputs = !page_inputs.is_empty();
                            let fallback_content = div()
                                .id(scroll_content_id)
                                .w_full()
                                .max_w(px(760.0))
                                .mx_auto()
                                .px(px(28.0))
                                .py(px(20.0))
                                .flex()
                                .flex_col()
                                .gap(px(10.0))
                                .when(has_inputs, |el| {
                                    el.child(self.render_form_bar(&page_inputs, &bt, cx))
                                })
                                .children(
                                    tab.blocks
                                        .iter()
                                        .enumerate()
                                        .map(|(i, b)| self.render_block(i, b, &bt, cx)),
                                );
                            scroll::Viewport::new(vp_id, fallback_content, Axis::Vertical)
                                .fill()
                                .track_scroll(&self.body_scroll)
                                .into_any_element()
                        }
                    }
                    BrowserRenderMode::Refs => {
                        let page_inputs = collect_page_inputs(&tab.blocks);
                        let has_inputs = !page_inputs.is_empty();
                        let filtered_refs =
                            filter_interactive_refs(&tab.interactive, &self.refs_filter_query);
                        let filter_active = !self.refs_filter_query.trim().is_empty();
                        let total_count = tab.interactive.len();
                        let shown_count = filtered_refs.len();

                        let filter_bar = div()
                            .w_full()
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(if self.refs_filter_focused {
                                bt.border_strong
                            } else {
                                bt.border
                            })
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                bicons::icon(glyph::Search)
                                    .size(px(12.5))
                                    .text_color(bt.text_faint),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.refs_filter_input.clone()),
                            )
                            .when(total_count > 0, |el| {
                                el.child(
                                    div()
                                        .font_family(font_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(bt.text_faint)
                                        .flex_none()
                                        .child(if filter_active {
                                            format!("{shown_count} / {total_count}")
                                        } else {
                                            format!("{total_count}")
                                        }),
                                )
                            })
                            .when(filter_active, |el| {
                                el.child(
                                    bt.ghost(("br-refs-filter-clear", pane_key))
                                        .size(px(20.0))
                                        .justify_center()
                                        .tooltip(|window, cx| {
                                            Tooltip::text("Clear filter (Esc)", window, cx)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_refs_filter(cx);
                                        }))
                                        .child(
                                            bicons::icon(glyph::X)
                                                .size(px(11.0))
                                                .text_color(bt.text_muted),
                                        ),
                                )
                            });

                        let refs_content = div()
                            .id(scroll_content_id)
                            .w_full()
                            .max_w(px(760.0))
                            .mx_auto()
                            .px(px(20.0))
                            .py(px(16.0))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(filter_bar)
                            .when(has_inputs, |el| {
                                el.child(self.render_form_bar(&page_inputs, &bt, cx))
                            })
                            .when(tab.interactive.is_empty(), |el| {
                                el.child(bt.empty_state(
                                    glyph::Globe,
                                    "No interactive elements on this page",
                                    "Navigate to a web page to inspect clickable links, buttons, and inputs.",
                                ))
                            })
                            .when(!tab.interactive.is_empty() && filtered_refs.is_empty(), |el| {
                                el.child(bt.empty_state(
                                    glyph::Search,
                                    "No matching refs",
                                    format!(
                                        "No elements match \"{}\". Try a label, role, URL, or [ref] number.",
                                        self.refs_filter_query.trim()
                                    ),
                                ))
                            })
                            .when(!filtered_refs.is_empty(), |el| {
                                el.child(bt.group_box().w_full().children(
                                    filtered_refs.into_iter().enumerate().map(|(i, item)| {
                                        let rid = item.ref_id;
                                        let is_input = item.role.starts_with("input[");
                                        let cur_val = item.value.clone();
                                        let subtitle = item
                                            .href
                                            .as_deref()
                                            .map(compact_href_label)
                                            .filter(|s| !s.is_empty())
                                            .or_else(|| {
                                                (!item.value.is_empty())
                                                    .then(|| format!("= {}", item.value))
                                            });
                                        bt.card_row(i == 0)
                                            .px(px(10.0))
                                            .py(px(7.0))
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(2.0))
                                                            .rounded(px(BezelTheme::control_radius()))
                                                            .bg(accent_color.opacity(0.14))
                                                            .font_family(font_mono.clone())
                                                            .text_size(px(10.0))
                                                            .text_color(accent_color)
                                                            .flex_none()
                                                            .child(format!("[{rid}]")),
                                                    )
                                                    .child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(2.0))
                                                            .rounded(px(BezelTheme::control_radius()))
                                                            .bg(bt.surface_raised)
                                                            .border_1()
                                                            .border_color(bt.border_faint)
                                                            .font_family(font_mono.clone())
                                                            .text_size(px(10.0))
                                                            .text_color(bt.text_muted)
                                                            .flex_none()
                                                            .child(item.role.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex()
                                                            .flex_col()
                                                            .child(
                                                                div()
                                                                    .text_size(px(12.0))
                                                                    .text_color(bt.text)
                                                                    .truncate()
                                                                    .child(item.label.clone()),
                                                            )
                                                            .when_some(subtitle, |el, sub| {
                                                                el.child(
                                                                    div()
                                                                        .text_size(px(10.5))
                                                                        .font_family(
                                                                            font_mono.clone(),
                                                                        )
                                                                        .text_color(bt.text_faint)
                                                                        .truncate()
                                                                        .child(sub),
                                                                )
                                                            }),
                                                    ),
                                            )
                                            .child(if is_input {
                                                bt.button("Edit", ButtonStyle::Secondary, None)
                                                    .id(SharedString::from(format!(
                                                        "br-ref-edit-{pane_key}-{rid}"
                                                    )))
                                                    .h(px(24.0))
                                                    .px(px(8.0))
                                                    .text_size(px(11.0))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.select_form_input(
                                                                rid,
                                                                cur_val.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            } else {
                                                bt.button("Click", ButtonStyle::Secondary, None)
                                                    .id(SharedString::from(format!(
                                                        "br-ref-click-{pane_key}-{rid}"
                                                    )))
                                                    .h(px(24.0))
                                                    .px(px(8.0))
                                                    .text_size(px(11.0))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.click_ref_async(
                                                                rid,
                                                                Some(window),
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            })
                                    }),
                                ))
                            });

                        scroll::Viewport::new(vp_id, refs_content, Axis::Vertical)
                            .fill()
                            .track_scroll(&self.body_scroll)
                            .into_any_element()
                    }
                    BrowserRenderMode::Source => {
                        let source_content = div().id(scroll_content_id).w_full().p(px(16.0)).child(
                            CodeBlock::new(
                                SharedString::from(format!(
                                    "br-raw-html-{pane_key}-{active_tab_id}"
                                )),
                                if tab.raw_html.is_empty() {
                                    "<!-- Built-in start page -->".to_string()
                                } else {
                                    tab.raw_html.chars().take(16000).collect()
                                },
                            )
                            .language("html"),
                        );
                        scroll::Viewport::new(vp_id, source_content, Axis::Vertical)
                            .fill()
                            .track_scroll(&self.body_scroll)
                            .into_any_element()
                    }
                }
            }
        } else {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(bt.empty_state(
                    glyph::Globe,
                    "No active tab",
                    "Press ⌘T or click + to open a new browser tab.",
                ))
                .into_any_element()
        };

        let side_panel_el: Option<AnyElement> = match self.side_panel {
            BrowserSidePanel::None => None,
            BrowserSidePanel::Bookmarks => {
                Some(self.render_bookmarks_sidebar(&bt, pane_key, &active_url, cx))
            }
            BrowserSidePanel::OnePassword => {
                Some(self.render_onepassword_sidebar(&bt, pane_key, &active_url, painter, cx))
            }
        };

        let context_menu_el = self.context_menu.render(
            format!("br-tab-context-menu-{pane_key}"),
            |view| &mut view.context_menu,
            window,
            cx,
        );

        let weak = cx.entity().downgrade();
        div()
            .on_children_prepainted(move |bounds, _, cx| {
                let Some(bar) = bounds.first() else { return };
                let narrow = bar.size.width < px(460.0);
                if narrow != compact {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        let _ = weak.update(cx, |view, cx| {
                            view.compact_toolbar = narrow;
                            cx.notify();
                        });
                    });
                }
            })
            .id(("browser-view", pane_key))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(font_sans)
            .key_context("Browser")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &Copy, window, cx| {
                if dispatch_webview_edit_action(window, WebViewEditAction::Copy) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|_, _: &Cut, window, cx| {
                if dispatch_webview_edit_action(window, WebViewEditAction::Cut) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|_, _: &Paste, window, cx| {
                if dispatch_webview_edit_action(window, WebViewEditAction::Paste) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|_, _: &SelectAll, window, cx| {
                if dispatch_webview_edit_action(window, WebViewEditAction::SelectAll) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(Self::handle_capture_key_down))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    focus_parent_window_view(window);
                    window.focus(&this.focus_handle, cx);
                    cx.emit(BrowserViewEvent::Focused(pane_id));
                }),
            )
            .child(tab_mode_bar)
            .children(compact_mode_bar)
            .child(omnibox_bar)
            .when_some(bookmarks_bar, |el, bar| el.child(bar))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(body),
                    )
                    .when_some(side_panel_el, |el, panel| el.child(panel)),
            )
            .children(context_menu_el)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_refs() -> Vec<BrowserInteractiveElement> {
        vec![
            BrowserInteractiveElement {
                ref_id: 1,
                role: "link".to_string(),
                label: "Documentation".to_string(),
                href: Some("https://docs.rs/gpui".to_string()),
                value: String::new(),
            },
            BrowserInteractiveElement {
                ref_id: 2,
                role: "input[search]".to_string(),
                label: "Search crates".to_string(),
                href: None,
                value: "bezel".to_string(),
            },
            BrowserInteractiveElement {
                ref_id: 14,
                role: "button".to_string(),
                label: "Sign in".to_string(),
                href: None,
                value: String::new(),
            },
        ]
    }

    #[test]
    fn truncate_chars_handles_multibyte_utf8_safely() {
        let emoji_title = "🚀 日本語のドキュメントページ — Meridian Browser Tab Title";
        let truncated = truncate_chars(emoji_title, 24);
        assert!(truncated.ends_with('…'));
        assert_eq!(truncated.chars().count(), 25);
        assert_eq!(truncate_chars("Short", 24), "Short");
    }

    #[test]
    fn is_safe_http_url_only_allows_http_and_https() {
        assert!(is_safe_http_url("http://localhost:3000"));
        assert!(is_safe_http_url("https://docs.rs/gpui"));
        assert!(!is_safe_http_url("about:meridian"));
        assert!(!is_safe_http_url("file:///etc/passwd"));
        assert!(!is_safe_http_url("javascript:alert(1)"));
        assert!(!is_safe_http_url("httpx://evil.example"));
    }

    #[test]
    fn filter_interactive_refs_matches_label_role_href_value_and_ref_id() {
        let items = sample_refs();
        assert_eq!(filter_interactive_refs(&items, "").len(), 3);
        assert_eq!(filter_interactive_refs(&items, "   ").len(), 3);

        let by_label = filter_interactive_refs(&items, "sign in");
        assert_eq!(by_label.len(), 1);
        assert_eq!(by_label[0].ref_id, 14);

        let by_href = filter_interactive_refs(&items, "docs.rs");
        assert_eq!(by_href.len(), 1);
        assert_eq!(by_href[0].ref_id, 1);

        let by_role_and_val = filter_interactive_refs(&items, "input bezel");
        assert_eq!(by_role_and_val.len(), 1);
        assert_eq!(by_role_and_val[0].ref_id, 2);

        let by_ref_bracket = filter_interactive_refs(&items, "[14]");
        assert_eq!(by_ref_bracket.len(), 1);
        assert_eq!(by_ref_bracket[0].ref_id, 14);

        let by_ref_num = filter_interactive_refs(&items, "2");
        assert_eq!(by_ref_num.len(), 1);
        assert_eq!(by_ref_num[0].ref_id, 2);

        assert!(filter_interactive_refs(&items, "nonexistent").is_empty());
    }

    #[test]
    fn tab_index_for_shortcut_digit_maps_1_through_9_safely() {
        assert_eq!(tab_index_for_shortcut_digit(1, 0), None);
        assert_eq!(tab_index_for_shortcut_digit(1, 3), Some(0));
        assert_eq!(tab_index_for_shortcut_digit(3, 3), Some(2));
        assert_eq!(tab_index_for_shortcut_digit(4, 3), None);
        // Cmd+9 jumps to the last open tab (standard browser behavior)
        assert_eq!(tab_index_for_shortcut_digit(9, 3), Some(2));
        assert_eq!(tab_index_for_shortcut_digit(9, 12), Some(11));
        assert_eq!(tab_index_for_shortcut_digit(0, 3), None);
    }

    #[test]
    fn parse_autofill_and_totp_outcomes_handle_valid_and_malformed_json() {
        assert_eq!(
            parse_autofill_outcome(Some(r#"{"filledUsername":true,"filledPassword":true}"#)),
            AutofillOutcome {
                filled_username: true,
                filled_password: true,
            }
        );
        assert_eq!(
            parse_autofill_outcome(Some(r#"{"filledUsername":true,"filledPassword":false}"#)),
            AutofillOutcome {
                filled_username: true,
                filled_password: false,
            }
        );
        assert_eq!(
            parse_autofill_outcome(Some("not-json")),
            AutofillOutcome::default()
        );
        assert_eq!(parse_autofill_outcome(None), AutofillOutcome::default());

        assert!(parse_totp_outcome(Some(r#"{"filledTotp":true}"#)));
        assert!(!parse_totp_outcome(Some(r#"{"filledTotp":false}"#)));
        assert!(!parse_totp_outcome(Some("{}")));
        assert!(!parse_totp_outcome(None));
    }

    #[test]
    fn bookmark_helpers_extract_default_title_initial_and_deterministic_color() {
        assert_eq!(
            bookmark_default_title("GitHub", "https://github.com/rust-lang"),
            "GitHub"
        );
        assert_eq!(
            bookmark_default_title("Start", "https://admin.example.com/login"),
            "admin.example.com"
        );
        assert_eq!(
            bookmark_default_title("", "https://docs.rs/gpui"),
            "docs.rs"
        );
        assert_eq!(bookmark_initial("My Site", "https://www.github.com"), "G");
        assert_eq!(bookmark_initial("ローカル", "about:meridian"), "ロ");
        assert_eq!(
            bookmark_dot_color("https://docs.rs/a", "Docs A"),
            bookmark_dot_color("https://docs.rs/b", "Docs B")
        );
    }
}
