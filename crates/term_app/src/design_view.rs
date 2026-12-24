mod canvas_input;

use canvas_input::{CanvasDocument, CanvasInput, frame_bootstrap, set_layer_script, wrapper_bridge};

use crate::components::{
    CodeBlock, SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent,
};
use crate::components::text_area::UndoHistory;
use crate::macos_webview::{
    NativeWebView, focus_parent_window_view, is_native_webview_supported,
};
use crate::theme::{AppThemeState, bezel_theme, px, ui_font_mono, ui_font_sans};
use bezel::icons::{self as bicons, Icon, glyph};
use bezel::theme::{TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    ButtonStyle, Buttons as _, Content as _, Layout as _, SplitStyle, Status as _, Takeover,
    status_dot,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, Bounds, ClickEvent, ClipboardItem, ContentMask, Context,
    DragMoveEvent, Empty, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, Rgba,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window, canvas, div,
    fill, point, rgb, size,
};
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;
use term_core::designs::{
    DesignLayerKind, DesignLayerNode, MockupFile, MockupFileKind, WireframeColor,
    WireframeSummary, delete_design, discover_mockup_files, duplicate_artboard,
    export_artboard_svg, extract_artboard_layers, extract_palette_swatches, is_figcraft_installed,
    load_design_artboards, marked_layer_html, offline_preview_html, offline_preview_html_with_script,
    summarize_artboard_html,
};
use term_core::{
    Artboard, DesignDoc, DesignViewport, PaneId, add_artboard, artboard_html_path, create_design,
    delete_artboard, export_standalone_gallery, list_designs, set_design_viewport, write_artboard_html,
};

const MAX_MOCKUP_FILE_BYTES: usize = 2 * 1024 * 1024;
const PREVIEW_DEBOUNCE_MS: u64 = 250;
const DEFAULT_LEFT_RAIL_WIDTH: f32 = 236.0;
const MIN_LEFT_RAIL_WIDTH: f32 = 180.0;
const MAX_LEFT_RAIL_WIDTH: f32 = 340.0;
const DEFAULT_RIGHT_INSPECTOR_WIDTH: f32 = 280.0;
const MIN_RIGHT_INSPECTOR_WIDTH: f32 = 230.0;
const MAX_RIGHT_INSPECTOR_WIDTH: f32 = 420.0;
const NARROW_INSPECTOR_COLLAPSE_PX: f32 = 960.0;
const NARROW_RAIL_COLLAPSE_PX: f32 = 740.0;
const COMPACT_TOPBAR_PX: f32 = 980.0;

#[derive(Debug, Clone)]
pub enum DesignViewEvent {
    Focused(PaneId),
    AskAgent { cwd: PathBuf, prompt: String, custom_request: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum RenderMode {
    #[default]
    LiveCanvas,
    Preview,
    Wireframe,
    Gallery,
}

impl RenderMode {
    fn label(self) -> &'static str {
        match self {
            Self::LiveCanvas => "Canvas",
            Self::Preview => "Preview",
            Self::Wireframe => "Wireframe",
            Self::Gallery => "Gallery",
        }
    }

    fn uses_native_canvas(self) -> bool {
        matches!(self, Self::LiveCanvas | Self::Preview)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum CanvasTool {
    #[default]
    Select,
    Frame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum CanvasZoom {
    #[default]
    Fit,
    Pct50,
    Pct75,
    Pct100,
    Pct125,
    Pct150,
}

impl CanvasZoom {
    const ALL: &'static [CanvasZoom] = &[
        Self::Fit,
        Self::Pct50,
        Self::Pct75,
        Self::Pct100,
        Self::Pct125,
        Self::Pct150,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Fit => "Fit",
            Self::Pct50 => "50%",
            Self::Pct75 => "75%",
            Self::Pct100 => "100%",
            Self::Pct125 => "125%",
            Self::Pct150 => "150%",
        }
    }

    fn fixed_scale(self) -> Option<f32> {
        match self {
            Self::Fit => None,
            Self::Pct50 => Some(0.50),
            Self::Pct75 => Some(0.75),
            Self::Pct100 => Some(1.0),
            Self::Pct125 => Some(1.25),
            Self::Pct150 => Some(1.50),
        }
    }

    fn zoom_in(self) -> Self {
        match self {
            Self::Pct50 => Self::Pct75,
            Self::Pct75 | Self::Fit => Self::Pct100,
            Self::Pct100 => Self::Pct125,
            Self::Pct125 | Self::Pct150 => Self::Pct150,
        }
    }

    fn zoom_out(self) -> Self {
        match self {
            Self::Pct150 => Self::Pct125,
            Self::Pct125 => Self::Pct100,
            Self::Pct100 | Self::Fit => Self::Pct75,
            Self::Pct75 | Self::Pct50 => Self::Pct50,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LeftRailTab {
    #[default]
    Layers,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum InspectorTab {
    #[default]
    Design,
    Inspect,
    Code,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum ActiveItem {
    #[default]
    Artboard,
    Mockup(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreatePromptKind {
    Design,
    Artboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarPopup {
    DesignPicker,
    ZoomMenu,
    ExportMenu,
    CreatePrompt(CreatePromptKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesignSplitSide {
    LeftRail,
    RightInspector,
}

#[derive(Clone, Copy)]
struct DesignSplitDrag {
    pane_key: u64,
    side: DesignSplitSide,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingDelete {
    Design {
        id: String,
        title: String,
    },
    Artboard {
        design_id: String,
        artboard_id: String,
        title: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Success,
    Danger,
    Info,
}

#[derive(Debug, Clone)]
struct StatusNotice {
    kind: NoticeKind,
    message: String,
}

/// Curated Design System Token presets that inject clean CSS custom properties
/// (`:root { ... }`) directly into HTML artboards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum DesignTokenPreset {
    #[default]
    BezelDark,
    BezelLight,
    KuzgunMono,
    EditorialPaper,
    Material3Dark,
    Material3Light,
}

impl DesignTokenPreset {
    pub(crate) const ALL: &'static [DesignTokenPreset] = &[
        Self::BezelDark,
        Self::BezelLight,
        Self::KuzgunMono,
        Self::EditorialPaper,
        Self::Material3Dark,
        Self::Material3Light,
    ];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::BezelDark => "bezel-dark",
            Self::BezelLight => "bezel-light",
            Self::KuzgunMono => "kuzgun-mono",
            Self::EditorialPaper => "editorial-paper",
            Self::Material3Dark => "material3-dark",
            Self::Material3Light => "material3-light",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::BezelDark => "Bezel Dark",
            Self::BezelLight => "Bezel Light",
            Self::KuzgunMono => "Kuzgun Mono",
            Self::EditorialPaper => "Editorial Paper",
            Self::Material3Dark => "Material 3 Dark",
            Self::Material3Light => "Material 3 Light",
        }
    }

    pub(crate) fn subtitle(self) -> &'static str {
        match self {
            Self::BezelDark => "Neutral obsidian chrome & crisp hairlines",
            Self::BezelLight => "Pure white canvas & soft recessed chrome",
            Self::KuzgunMono => "Monochrome graphite & high-contrast ink",
            Self::EditorialPaper => "Warm archival cream, ink & terracotta",
            Self::Material3Dark => "Tonal elevation & expressive lavender",
            Self::Material3Light => "Soft lavender surfaces & deep violet",
        }
    }

    pub(crate) fn preview_swatches(self) -> [u32; 4] {
        match self {
            Self::BezelDark => [0x060606, 0x121215, 0xf4f4f5, 0x7c8cff],
            Self::BezelLight => [0xf4f4f5, 0xffffff, 0x111113, 0x2f6df6],
            Self::KuzgunMono => [0x09090b, 0x16161a, 0xe4e4e7, 0xa1a1aa],
            Self::EditorialPaper => [0xf7f3eb, 0xfffdf8, 0x1f1c18, 0xc25b38],
            Self::Material3Dark => [0x141218, 0x211f26, 0xe6e0e9, 0xd0bcff],
            Self::Material3Light => [0xfef7ff, 0xf3edf7, 0x1d1b20, 0x6750a4],
        }
    }

    pub(crate) fn css_root_block(self) -> &'static str {
        match self {
            Self::BezelDark => {
                r##"    :root {
      --bg: #060606;
      --surface: #0e0e10;
      --surface-card: #151518;
      --surface-raised: #1e1e22;
      --border: #27272c;
      --primary: #f4f4f5;
      --on-primary: #09090b;
      --accent: #7c8cff;
      --on-surface: #f4f4f5;
      --muted: #9898a2;
      --radius: 10px;
      --font-sans: "Geist", -apple-system, BlinkMacSystemFont, sans-serif;
      --font-mono: "Geist Mono", ui-monospace, monospace;
    }"##
            }
            Self::BezelLight => {
                r##"    :root {
      --bg: #f4f4f5;
      --surface: #ffffff;
      --surface-card: #fafafa;
      --surface-raised: #ededf0;
      --border: #e1e1e6;
      --primary: #111113;
      --on-primary: #ffffff;
      --accent: #2f6df6;
      --on-surface: #111113;
      --muted: #64646f;
      --radius: 10px;
      --font-sans: "Geist", -apple-system, BlinkMacSystemFont, sans-serif;
      --font-mono: "Geist Mono", ui-monospace, monospace;
    }"##
            }
            Self::KuzgunMono => {
                r##"    :root {
      --bg: #09090b;
      --surface: #111114;
      --surface-card: #18181c;
      --surface-raised: #232329;
      --border: #2e2e36;
      --primary: #e4e4e7;
      --on-primary: #09090b;
      --accent: #a1a1aa;
      --on-surface: #f4f4f5;
      --muted: #71717a;
      --radius: 6px;
      --font-sans: "Geist", -apple-system, BlinkMacSystemFont, sans-serif;
      --font-mono: "Geist Mono", ui-monospace, monospace;
    }"##
            }
            Self::EditorialPaper => {
                r##"    :root {
      --bg: #f7f3eb;
      --surface: #fffdf8;
      --surface-card: #f2ece0;
      --surface-raised: #e8e0d0;
      --border: #d9cfbd;
      --primary: #1f1c18;
      --on-primary: #fffdf8;
      --accent: #c25b38;
      --on-surface: #1f1c18;
      --muted: #6c6356;
      --radius: 8px;
      --font-sans: "Iowan Old Style", "Georgia", serif;
      --font-mono: "Geist Mono", ui-monospace, monospace;
    }"##
            }
            Self::Material3Dark => {
                r##"    :root {
      --surface: #141218;
      --surface-container: #211f26;
      --surface-container-high: #2b2930;
      --primary: #d0bcff;
      --on-primary: #381e72;
      --secondary-container: #4a4458;
      --on-surface: #e6e0e9;
      --muted: #cac4d0;
      --outline: #49454f;
    }"##
            }
            Self::Material3Light => {
                r##"    :root {
      --surface: #fef7ff;
      --surface-container: #f3edf7;
      --surface-container-high: #ece6f0;
      --primary: #6750a4;
      --on-primary: #ffffff;
      --secondary-container: #e8def8;
      --on-surface: #1d1b20;
      --muted: #49454f;
      --outline: #79747e;
    }"##
            }
        }
    }
}

#[derive(Debug, Clone)]
struct CachedArtboard {
    html: String,
    preview_html: String,
    summary: WireframeSummary,
    layers: Vec<DesignLayerNode>,
    saved_html: Option<String>,
}

impl CachedArtboard {
    fn from_html(html: String) -> Self {
        let summary = summarize_artboard_html(&html);
        Self::from_loaded(html, summary)
    }

    fn from_loaded(html: String, summary: WireframeSummary) -> Self {
        let layers = extract_artboard_layers(&html);
        Self {
            preview_html: html.clone(),
            html,
            summary,
            layers,
            saved_html: None,
        }
    }

    fn is_dirty(&self) -> bool {
        self.saved_html.is_some()
    }

    fn edit(&mut self, html: String) {
        let previous = std::mem::replace(&mut self.html, html);
        let saved = self.saved_html.take().unwrap_or(previous);
        self.mark_saved(saved);
    }

    // Keep native, wireframe and gallery previews on the same source revision.
    fn refresh_preview(&mut self) -> bool {
        if self.preview_html == self.html {
            return false;
        }
        self.preview_html.clone_from(&self.html);
        self.summary = summarize_artboard_html(&self.html);
        self.layers = extract_artboard_layers(&self.html);
        true
    }

    fn mark_saved(&mut self, saved: String) {
        let unchanged = self.html == saved
            || (saved.contains('\r')
                && self.html == saved.replace("\r\n", "\n").replace('\r', "\n"));
        self.saved_html = (!unchanged).then_some(saved);
    }
}

#[derive(Debug, Clone)]
struct CachedMockupAsset {
    content: String,
    palette: Vec<WireframeColor>,
    layers: Vec<DesignLayerNode>,
    summary: WireframeSummary,
    byte_count: usize,
    line_count: usize,
}

type ArtboardKey = (String, String);

struct LoadedWorkspace {
    designs: Vec<DesignDoc>,
    cache: HashMap<ArtboardKey, CachedArtboard>,
    mockups: Vec<MockupFile>,
    figcraft_installed: bool,
}

enum DesignIoOp {
    LoadWorkspace {
        seed_if_empty: bool,
        generation: u64,
    },
    LoadMockupAsset {
        path: PathBuf,
        kind: MockupFileKind,
    },
    CreateDesign {
        raw_title: String,
    },
    AddArtboard {
        design_id: String,
        raw_title: String,
    },
    DuplicateArtboard {
        design_id: String,
        source_artboard_id: String,
    },
    SaveArtboard {
        design_id: String,
        artboard_id: String,
        artboard_title: String,
    },
    SetViewport {
        design_id: String,
        viewport: DesignViewport,
    },
    DeleteDesign {
        id: String,
        title: String,
    },
    DeleteArtboard {
        design_id: String,
        artboard_id: String,
        title: String,
    },
    ExportGallery {
        design_id: String,
    },
    ExportAndOpenInFigCraft {
        design_id: String,
        artboard_id: String,
        artboard_title: String,
    },
    FlushAndOpenArtboard {
        design_id: String,
        artboard_id: String,
        title: String,
    },
    FlushAndAskAgent {
        design_id: String,
        artboard_id: String,
        artboard_title: String,
        prompt: String,
        custom_request: String,
        source_html: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
enum DesignWriteScope<T> {
    Workspace,
    Design(T),
    Artboard(T, T),
}

impl<T: AsRef<str>> DesignWriteScope<T> {
    fn conflicts(&self, design_id: &str, artboard_id: &str) -> bool {
        let matches_id = |scope: &str, target: &str| target.is_empty() || scope == target;
        match self {
            Self::Workspace => true,
            Self::Design(id) => matches_id(id.as_ref(), design_id),
            Self::Artboard(d, a) => matches_id(d.as_ref(), design_id) && matches_id(a.as_ref(), artboard_id),
        }
    }
}

impl DesignWriteScope<&str> {
    fn into_owned(self) -> DesignWriteScope<String> {
        match self {
            Self::Workspace => DesignWriteScope::Workspace,
            Self::Design(id) => DesignWriteScope::Design(id.to_owned()),
            Self::Artboard(d, a) => DesignWriteScope::Artboard(d.to_owned(), a.to_owned()),
        }
    }
}

impl DesignIoOp {
    fn write_scope(&self) -> Option<DesignWriteScope<&str>> {
        use DesignWriteScope::{Artboard, Design, Workspace};
        match self {
            Self::LoadWorkspace { seed_if_empty: true, .. } | Self::CreateDesign { .. } => {
                Some(Workspace)
            }
            Self::LoadWorkspace { .. } | Self::LoadMockupAsset { .. } => None,
            Self::AddArtboard { design_id, .. }
            | Self::DuplicateArtboard { design_id, .. }
            | Self::SetViewport { design_id, .. }
            | Self::DeleteDesign { id: design_id, .. }
            | Self::DeleteArtboard { design_id, .. }
            | Self::ExportGallery { design_id } => Some(Design(design_id)),
            Self::SaveArtboard { design_id, artboard_id, .. }
            | Self::ExportAndOpenInFigCraft { design_id, artboard_id, .. }
            | Self::FlushAndOpenArtboard { design_id, artboard_id, .. }
            | Self::FlushAndAskAgent { design_id, artboard_id, .. } => {
                Some(Artboard(design_id, artboard_id))
            }
        }
    }
}

/// FigCraft-grade native 3-panel Design Studio workbench with an infinite dot-grid canvas,
/// real parsed DOM Layers hierarchy, live embedded macOS `WKWebView` / native GPUI Wireframe /
/// multi-artboard Gallery modes, floating bottom canvas tool dock, contextual Design/Inspect/Code
/// inspector, AI Design Prompt integration, and 1-click FigCraft SVG handoff.
pub struct DesignStudioView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    designs: Vec<DesignDoc>,
    active_design_id: Option<String>,
    selected_artboard_id: Option<String>,
    artboard_cache: HashMap<ArtboardKey, CachedArtboard>,
    manual_preview: bool,
    mockup_files: Vec<MockupFile>,
    mockup_asset_cache: HashMap<PathBuf, CachedMockupAsset>,
    loading_mockup: Option<PathBuf>,
    active_item: ActiveItem,
    selected_layer_id: Option<String>,
    figcraft_installed: bool,
    render_mode: RenderMode,
    canvas_tool: CanvasTool,
    canvas_zoom: CanvasZoom,
    left_rail_tab: LeftRailTab,
    inspector_tab: InspectorTab,
    rail_takeover: Takeover,
    inspector_takeover: Takeover,
    left_rail_width: f32,
    right_inspector_width: f32,
    dragging_split: Option<DesignSplitSide>,
    pane_width_px: Rc<Cell<f32>>,
    pages_section_open: bool,
    layers_section_open: bool,
    layers_frame_expanded: bool,
    tokens_section_open: bool,
    toolbar_popup: Popup<ToolbarPopup>,
    pending_delete: Option<PendingDelete>,
    status_notice: Option<StatusNotice>,
    loading: bool,
    in_flight_saves: usize,
    exporting: bool,
    load_generation: u64,
    webview_reload_nonce: u64,
    studio_webview: Rc<RefCell<Option<NativeWebView>>>,
    loaded_canvas: Rc<Cell<Option<CanvasDocument>>>,
    displayed_layer: Rc<RefCell<Option<String>>>,
    canvas_input: smol::channel::Sender<String>,
    _canvas_input_task: Task<()>,
    host_visible: Rc<Cell<bool>>,
    source_editor: Entity<TextArea>,
    source_editor_key: Option<ArtboardKey>,
    source_histories: HashMap<ArtboardKey, UndoHistory>,
    agent_prompt_input: Entity<TextInput>,
    create_title_input: Entity<TextInput>,
    io_queue: VecDeque<DesignIoOp>,
    io_in_flight: bool,
    in_flight_write: Option<DesignWriteScope<String>>,
    _io_task: Option<Task<()>>,
    _preview_debounce_task: Option<Task<()>>,
    pub focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Drop for DesignStudioView {
    fn drop(&mut self) {
        self.host_visible.set(false);
        *self.studio_webview.borrow_mut() = None;
    }
}

impl EventEmitter<DesignViewEvent> for DesignStudioView {}

impl Focusable for DesignStudioView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DesignStudioView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();

        let source_editor = cx.new(|cx| {
            TextArea::new("Edit HTML/CSS artboard source...", cx)
                .with_font_size(px(12.0))
                .monospace(true)
                .syntax_language(Some("html".to_string()))
                .fill_height(true)
                .show_line_numbers(true)
                .submit_mode(SubmitMode::CmdEnter)
        });

        let agent_prompt_input = cx.new(|cx| {
            TextInput::new(
                "Ask Emu to redesign this screen, add a pricing table, tweak colors…",
                cx,
            )
            .with_font_size(px(11.5))
        });

        let create_title_input = cx.new(|cx| {
            TextInput::new("Enter title… (Enter to create, Esc to cancel)", cx)
                .with_font_size(px(12.0))
        });

        let source_focus = source_editor.read(cx).focus_handle(cx);
        let agent_focus = agent_prompt_input.read(cx).focus_handle(cx);
        let create_focus = create_title_input.read(cx).focus_handle(cx);

        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|this, cx| {
            let manual = cx.global::<AppThemeState>().settings.design_manual_preview;
            if this.manual_preview != manual {
                this.manual_preview = manual;
                this._preview_debounce_task = None;
                if !manual {
                    let refresh_canvas = matches!(this.active_item, ActiveItem::Artboard)
                        && !this.preview_matches_layers();
                    for entry in this.artboard_cache.values_mut() {
                        entry.refresh_preview();
                    }
                    if refresh_canvas {
                        this.selected_layer_id = None;
                        this.webview_reload_nonce = this.webview_reload_nonce.wrapping_add(1);
                    }
                }
            }
            cx.notify();
        })];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        let focus_in_sub = cx.on_focus_in(&focus_handle, window, |this, window, cx| {
            focus_parent_window_view(window);
            cx.emit(DesignViewEvent::Focused(this.pane_id));
        });
        let source_focus_sub = cx.on_focus_in(&source_focus, window, |_, window, _| {
            focus_parent_window_view(window);
        });
        let agent_focus_sub = cx.on_focus_in(&agent_focus, window, |_, window, _| {
            focus_parent_window_view(window);
        });
        let create_focus_sub = cx.on_focus_in(&create_focus, window, |_, window, _| {
            focus_parent_window_view(window);
        });
        let editor_obs = cx.observe(&source_editor, |_, _, cx| cx.notify());
        let editor_sub = cx.subscribe_in(&source_editor, window, |this, _, event, _, cx| {
            match event {
                TextAreaEvent::Changed => this.on_source_editor_changed(cx),
                TextAreaEvent::Submit => this.save_selected_artboard(cx),
                TextAreaEvent::Cancel if this.pending_delete.is_some() => {
                    this.pending_delete = None;
                    cx.notify();
                }
                _ => {}
            }
        });

        let agent_sub = cx.subscribe_in(&agent_prompt_input, window, |this, _, event, _, cx| {
            if matches!(event, TextInputEvent::Submit) {
                this.ask_agent_to_iterate(cx);
            }
        });

        let create_sub =
            cx.subscribe_in(&create_title_input, window, |this, _, event, window, cx| {
                match event {
                    TextInputEvent::Submit => this.submit_create_prompt(window, cx),
                    TextInputEvent::Cancel => this.close_create_prompt(window, cx),
                    _ => {}
                }
            });

        subscriptions.extend([
            focus_in_sub,
            source_focus_sub,
            agent_focus_sub,
            create_focus_sub,
            editor_obs,
            editor_sub,
            agent_sub,
            create_sub,
        ]);

        let initial_width = f32::from(window.viewport_size().width);
        let (canvas_input, messages) = smol::channel::bounded::<String>(32);
        let canvas_input_task = cx.spawn_in(window, async move |this, cx| {
            while let Ok(message) = messages.recv().await {
                if this
                    .update_in(cx, |view, window, cx| view.handle_canvas_input(&message, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });

        let mut view = Self {
            pane_id,
            root_dir,
            designs: Vec::new(),
            active_design_id: None,
            selected_artboard_id: None,
            artboard_cache: HashMap::new(),
            manual_preview: cx.global::<AppThemeState>().settings.design_manual_preview,
            mockup_files: Vec::new(),
            mockup_asset_cache: HashMap::new(),
            loading_mockup: None,
            active_item: ActiveItem::Artboard,
            selected_layer_id: None,
            figcraft_installed: false,
            render_mode: RenderMode::LiveCanvas,
            canvas_tool: CanvasTool::Select,
            canvas_zoom: CanvasZoom::Fit,
            left_rail_tab: LeftRailTab::Layers,
            inspector_tab: InspectorTab::Design,
            rail_takeover: Takeover::default(),
            inspector_takeover: Takeover::default(),
            left_rail_width: DEFAULT_LEFT_RAIL_WIDTH,
            right_inspector_width: DEFAULT_RIGHT_INSPECTOR_WIDTH,
            dragging_split: None,
            pane_width_px: Rc::new(Cell::new(initial_width)),
            pages_section_open: true,
            layers_section_open: true,
            layers_frame_expanded: true,
            tokens_section_open: false,
            toolbar_popup: Popup::default(),
            pending_delete: None,
            status_notice: None,
            loading: true,
            in_flight_saves: 0,
            exporting: false,
            load_generation: 0,
            webview_reload_nonce: 0,
            studio_webview: Rc::new(RefCell::new(None)),
            loaded_canvas: Rc::new(Cell::new(None)),
            displayed_layer: Rc::new(RefCell::new(None)),
            canvas_input,
            _canvas_input_task: canvas_input_task,
            host_visible: Rc::new(Cell::new(true)),
            source_editor,
            source_editor_key: None,
            source_histories: HashMap::new(),
            agent_prompt_input,
            create_title_input,
            io_queue: VecDeque::new(),
            io_in_flight: false,
            in_flight_write: None,
            _io_task: None,
            _preview_debounce_task: None,
            focus_handle,
            _subscriptions: subscriptions,
        };
        view.load_workspace_async(true, cx);
        view
    }

    /// Controls whether the native `WKWebView` subview hosted by this `DesignStudioView` is
    /// allowed to be visible. Immediately hides the `WKWebView` when `false` so it never floats
    /// over overlays, Command Palette, Primary Views, split resizes, pane drags, or inactive tabs.
    pub fn set_host_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let prev = self.host_visible.replace(visible);
        if prev == visible {
            return;
        }
        if !visible {
            self.hide_studio_webview();
        } else {
            cx.notify();
        }
    }

    fn hide_studio_webview(&self) {
        if let Some(wv) = self.studio_webview.borrow_mut().as_mut() {
            wv.set_visible(false);
        }
    }

    fn is_narrow_inspector(&self) -> bool {
        self.pane_width_px.get() < NARROW_INSPECTOR_COLLAPSE_PX
    }

    fn is_narrow_pane(&self) -> bool {
        self.pane_width_px.get() < NARROW_RAIL_COLLAPSE_PX
    }

    fn is_compact_topbar(&self) -> bool {
        self.pane_width_px.get() < COMPACT_TOPBAR_PX
    }

    fn is_rail_open(&self) -> bool {
        self.rail_takeover.get(!self.is_narrow_pane())
    }

    fn toggle_rail(&mut self, cx: &mut Context<Self>) {
        let auto = !self.is_narrow_pane();
        self.rail_takeover.toggle(auto);
        cx.notify();
    }

    fn is_inspector_open(&self) -> bool {
        self.inspector_takeover.get(!self.is_narrow_inspector())
    }

    fn toggle_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let auto = !self.is_narrow_inspector();
        self.inspector_takeover.toggle(auto);
        if !self.is_inspector_open() {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    fn force_open_inspector(&mut self) {
        let auto = !self.is_narrow_inspector();
        if !self.inspector_takeover.get(auto) {
            self.inspector_takeover.toggle(auto);
        }
    }

    fn focus_ai_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.force_open_inspector();
        self.inspector_tab = InspectorTab::Design;
        focus_parent_window_view(window);
        self.agent_prompt_input.update(cx, |input, cx| {
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn has_active_overlay(&self) -> bool {
        self.toolbar_popup.get().is_some() || self.dragging_split.is_some()
    }

    pub fn display_title(&self) -> SharedString {
        if let Some(mockup) = self.selected_mockup() {
            SharedString::from(format!("design · {}", mockup.name))
        } else if let Some(doc) = self.active_design() {
            SharedString::from(format!("design · {}", doc.title))
        } else {
            SharedString::from("design studio")
        }
    }

    fn active_design(&self) -> Option<&DesignDoc> {
        let id = self.active_design_id.as_deref()?;
        self.designs.iter().find(|d| d.id == id)
    }

    fn selected_artboard(&self) -> Option<&Artboard> {
        let doc = self.active_design()?;
        let ab_id = self.selected_artboard_id.as_deref()?;
        doc.artboards.iter().find(|a| a.id == ab_id)
    }

    fn selected_mockup(&self) -> Option<&MockupFile> {
        match &self.active_item {
            ActiveItem::Mockup(path) => self.mockup_files.iter().find(|m| &m.abs_path == path),
            ActiveItem::Artboard => None,
        }
    }

    fn selected_cache_key(&self) -> Option<ArtboardKey> {
        Some((
            self.active_design_id.clone()?,
            self.selected_artboard_id.clone()?,
        ))
    }

    fn selected_cached(&self) -> Option<&CachedArtboard> {
        let key = self.selected_cache_key()?;
        self.artboard_cache.get(&key)
    }

    fn active_layers(&self) -> &[DesignLayerNode] {
        if let Some(mockup) = self.selected_mockup() {
            return self
                .mockup_asset_cache
                .get(&mockup.abs_path)
                .map(|c| c.layers.as_slice())
                .unwrap_or(&[]);
        }
        self.selected_cached()
            .map(|c| c.layers.as_slice())
            .unwrap_or(&[])
    }

    fn selected_layer(&self) -> Option<&DesignLayerNode> {
        let target = self.selected_layer_id.as_deref()?;
        self.active_layers().iter().find(|l| l.id == target)
    }

    fn select_layer(&mut self, layer_id: String, open_inspect: bool, cx: &mut Context<Self>) {
        self.selected_layer_id = Some(layer_id);
        if open_inspect {
            self.force_open_inspector();
            self.inspector_tab = InspectorTab::Inspect;
        }
        cx.notify();
    }

    fn is_selected_dirty(&self) -> bool {
        matches!(self.active_item, ActiveItem::Artboard)
            && self.selected_cached().is_some_and(CachedArtboard::is_dirty)
    }

    pub(crate) fn design_busy(&self, design_id: &str, artboard_id: &str) -> bool {
        let matches_id = |id: &str, target: &str| target.is_empty() || id == target;
        ((!design_id.is_empty() || !artboard_id.is_empty())
            && self.artboard_cache.iter().any(|((d, a), entry)| {
                entry.is_dirty() && matches_id(d, design_id) && matches_id(a, artboard_id)
            }))
            || self
                .in_flight_write
                .as_ref()
                .is_some_and(|write| write.conflicts(design_id, artboard_id))
            || self.io_queue.iter().filter_map(DesignIoOp::write_scope)
                .any(|write| write.conflicts(design_id, artboard_id))
    }

    pub(crate) fn refresh_designs(&mut self, cx: &mut Context<Self>) {
        self.load_workspace_async(false, cx);
    }

    pub(crate) fn accept_design_update(
        &mut self,
        design_id: &str,
        artboard_id: &str,
        html: &str,
        cx: &mut Context<Self>,
    ) {
        let key = (design_id.to_owned(), artboard_id.to_owned());
        if self.artboard_cache.get(&key).is_none_or(|entry| entry.html != html) {
            self.source_histories.remove(&key);
            if self.source_editor_key.as_ref() == Some(&key) {
                self.source_editor_key = None;
            }
            self.artboard_cache.insert(key.clone(), CachedArtboard::from_html(html.to_owned()));
            if self.selected_cache_key().as_ref() == Some(&key) {
                if matches!(self.active_item, ActiveItem::Artboard) {
                    self.selected_layer_id = None;
                }
                self.sync_editor_from_selected_cache(cx);
            }
        }
        // A load that started before the write must not reinstall its old HTML.
        if self.loading
            || !self.designs.iter().any(|doc| {
                doc.id == design_id && doc.artboards.iter().any(|artboard| artboard.id == artboard_id)
            })
        {
            self.refresh_designs(cx);
        } else {
            cx.notify();
        }
    }

    fn is_saving(&self) -> bool {
        self.in_flight_saves > 0
    }

    fn has_queued_load(&self) -> bool {
        self.io_queue
            .iter()
            .any(|op| matches!(op, DesignIoOp::LoadWorkspace { .. }))
    }

    fn bump_load_generation(&mut self) -> u64 {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.load_generation
    }

    pub(super) fn agent_launch_cancelled(&mut self, cx: &mut Context<Self>) {
        self.set_notice(NoticeKind::Danger, "Workspace changed. Select the artboard and ask Emu again.", cx);
    }

    fn set_notice(&mut self, kind: NoticeKind, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status_notice = Some(StatusNotice {
            kind,
            message: message.into(),
        });
        cx.notify();
    }

    fn enqueue_io(&mut self, op: DesignIoOp, cx: &mut Context<Self>) {
        self.io_queue.push_back(op);
        if !self.io_in_flight {
            self.pump_io_queue(cx);
        }
    }

    fn finish_io_op(&mut self, cx: &mut Context<Self>) {
        self.io_in_flight = false;
        self.in_flight_write = None;
        self._io_task = None;
        self.pump_io_queue(cx);
    }

    fn pump_io_queue(&mut self, cx: &mut Context<Self>) {
        if self.io_in_flight {
            return;
        }
        while let Some(op) = self.io_queue.pop_front() {
            let write_scope = op.write_scope().map(DesignWriteScope::into_owned);
            if let Some(task) = self.start_io_op(op, cx) {
                self.io_in_flight = true;
                self.in_flight_write = write_scope;
                self._io_task = Some(task);
                return;
            }
        }
    }

    fn start_io_op(&mut self, op: DesignIoOp, cx: &mut Context<Self>) -> Option<Task<()>> {
        let root_dir = self.root_dir.clone();
        match op {
            DesignIoOp::LoadWorkspace {
                seed_if_empty,
                generation,
            } => {
                if self.load_generation != generation {
                    self.loading = self.has_queued_load();
                    cx.notify();
                    return None;
                }
                Some(cx.spawn(async move |this, cx| {
                    let loaded = cx
                        .background_executor()
                        .spawn(async move {
                            let mut designs = list_designs(&root_dir);
                            if seed_if_empty
                                && designs.is_empty()
                                && let Ok(initial) =
                                    create_design(&root_dir, "App Screens", DesignViewport::Desktop)
                            {
                                designs.push(initial);
                            }
                            let mut cache = HashMap::new();
                            for doc in &designs {
                                for (ab_id, html, summary) in load_design_artboards(&root_dir, doc)
                                {
                                    cache.insert(
                                        (doc.id.clone(), ab_id),
                                        CachedArtboard::from_loaded(html, summary),
                                    );
                                }
                            }
                            let mockups = discover_mockup_files(&root_dir);
                            let figcraft_installed = is_figcraft_installed();
                            LoadedWorkspace {
                                designs,
                                cache,
                                mockups,
                                figcraft_installed,
                            }
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        if view.load_generation == generation {
                            view.loading = view.has_queued_load();
                            let prev_selected = view.selected_cache_key();
                            view.designs = loaded.designs;
                            view.mockup_files = loaded.mockups;
                            view.figcraft_installed = loaded.figcraft_installed;
                            view.mockup_asset_cache
                                .retain(|p, _| view.mockup_files.iter().any(|m| &m.abs_path == p));

                            let mut merged_cache = loaded.cache;
                            for (key, entry) in std::mem::take(&mut view.artboard_cache) {
                                let unchanged = merged_cache.get(&key)
                                    .is_some_and(|loaded| loaded.html == entry.html);
                                if entry.is_dirty() || (view.manual_preview && unchanged) {
                                    merged_cache.insert(key, entry);
                                } else if !unchanged {
                                    view.source_histories.remove(&key);
                                    if view.source_editor_key.as_ref() == Some(&key) {
                                        view.source_editor_key = None;
                                    }
                                    if prev_selected.as_ref() == Some(&key)
                                        && matches!(view.active_item, ActiveItem::Artboard)
                                    {
                                        view.selected_layer_id = None;
                                    }
                                }
                            }
                            view.artboard_cache = merged_cache;

                            if let ActiveItem::Mockup(ref p) = view.active_item
                                && !view.mockup_files.iter().any(|m| &m.abs_path == p)
                            {
                                view.active_item = ActiveItem::Artboard;
                            }

                            if view
                                .active_design_id
                                .as_deref()
                                .is_none_or(|id| !view.designs.iter().any(|d| d.id == id))
                            {
                                view.active_design_id = view.designs.first().map(|d| d.id.clone());
                            }
                            view.ensure_valid_artboard_selection();
                            if prev_selected != view.selected_cache_key()
                                && matches!(view.active_item, ActiveItem::Artboard)
                            {
                                view.selected_layer_id = None;
                            }
                            view.sync_editor_from_selected_cache(cx);
                            view.webview_reload_nonce = view.webview_reload_nonce.wrapping_add(1);
                            cx.notify();
                        } else {
                            view.loading = view.has_queued_load();
                            cx.notify();
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::LoadMockupAsset { path, kind } => Some(cx.spawn(async move |this, cx| {
                let target_path = path.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let meta = fs::metadata(&target_path)?;
                        if meta.len() as usize > MAX_MOCKUP_FILE_BYTES {
                            return Err(anyhow::anyhow!(
                                "Mockup file exceeds 2 MB preview limit ({} KB)",
                                meta.len() / 1024
                            ));
                        }
                        let raw = fs::read_to_string(&target_path)?;
                        let palette = extract_palette_swatches(&raw);
                        let (layers, summary) = if kind == MockupFileKind::Html {
                            (extract_artboard_layers(&raw), summarize_artboard_html(&raw))
                        } else {
                            (Vec::new(), WireframeSummary::default())
                        };
                        let byte_count = raw.len();
                        let line_count = raw.lines().count();
                        Ok::<_, anyhow::Error>(CachedMockupAsset {
                            content: raw,
                            palette,
                            layers,
                            summary,
                            byte_count,
                            line_count,
                        })
                    })
                    .await;

                let _ = this.update(cx, |view, cx| {
                    if view.loading_mockup.as_ref() == Some(&path) {
                        view.loading_mockup = None;
                    }
                    match res {
                        Ok(cached) => {
                            view.mockup_asset_cache.insert(path, cached);
                            view.webview_reload_nonce = view.webview_reload_nonce.wrapping_add(1);
                            cx.notify();
                        }
                        Err(err) => {
                            view.set_notice(
                                NoticeKind::Danger,
                                format!("Failed to load mockup preview: {err}"),
                                cx,
                            );
                        }
                    }
                    view.finish_io_op(cx);
                });
            })),
            DesignIoOp::CreateDesign { raw_title } => {
                let title = if raw_title.is_empty() {
                    format!("Design {}", self.designs.len() + 1)
                } else {
                    raw_title
                };
                let viewport = self
                    .active_design()
                    .map(|d| d.viewport)
                    .unwrap_or(DesignViewport::Desktop);
                Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let doc = create_design(&root_dir, &title, viewport)?;
                            let loaded = load_design_artboards(&root_dir, &doc);
                            Ok::<_, anyhow::Error>((doc, loaded))
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        match result {
                            Ok((doc, loaded)) => {
                                let design_id = doc.id.clone();
                                let first_ab = doc.artboards.first().map(|a| a.id.clone());
                                let title_label = doc.title.clone();
                                for (ab_id, html, summary) in loaded {
                                    let key = (design_id.clone(), ab_id);
                                    view.artboard_cache.insert(
                                        key,
                                        CachedArtboard::from_loaded(html, summary),
                                    );
                                }
                                view.designs.push(doc);
                                view.designs.sort_by_key(|d| d.title.to_lowercase());
                                view.active_design_id = Some(design_id);
                                view.selected_artboard_id = first_ab;
                                view.active_item = ActiveItem::Artboard;
                                view.left_rail_tab = LeftRailTab::Layers;
                                view.selected_layer_id = None;
                                view.sync_editor_from_selected_cache(cx);
                                view.set_notice(
                                    NoticeKind::Success,
                                    format!("Created design \"{title_label}\""),
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Create design failed: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::AddArtboard {
                design_id,
                raw_title,
            } => {
                let mut doc = self.designs.iter().find(|d| d.id == design_id).cloned()?;
                Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let ab = add_artboard(&root_dir, &mut doc, &raw_title)?;
                            let html = term_core::read_artboard_html(&root_dir, &doc.id, &ab.id)
                                .unwrap_or_default();
                            let summary = summarize_artboard_html(&html);
                            Ok::<_, anyhow::Error>((doc.id, ab, html, summary))
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        match result {
                            Ok((d_id, ab, html, summary)) => {
                                if let Some(slot) = view.designs.iter_mut().find(|d| d.id == d_id)
                                    && !slot.artboards.iter().any(|existing| existing.id == ab.id)
                                {
                                    slot.artboards.push(ab.clone());
                                }
                                let key = (d_id.clone(), ab.id.clone());
                                view.artboard_cache.insert(
                                    key,
                                    CachedArtboard::from_loaded(html, summary),
                                );
                                if view.active_design_id.as_deref() == Some(d_id.as_str()) {
                                    view.selected_artboard_id = Some(ab.id.clone());
                                    view.active_item = ActiveItem::Artboard;
                                    view.selected_layer_id = None;
                                    view.sync_editor_from_selected_cache(cx);
                                }
                                view.set_notice(
                                    NoticeKind::Success,
                                    format!("Added artboard \"{}\"", ab.title),
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Add artboard failed: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::DuplicateArtboard {
                design_id,
                source_artboard_id,
            } => {
                let mut doc = self.designs.iter().find(|d| d.id == design_id).cloned()?;
                let source_key = (design_id, source_artboard_id.clone());
                let dirty_override = self
                    .artboard_cache
                    .get(&source_key)
                    .filter(|c| c.is_dirty())
                    .map(|c| c.html.clone());
                Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            let mut saved = false;
                            let duplicate = (|| {
                                if let Some(html) = &dirty_override {
                                    write_artboard_html(&root_dir, &doc.id, &source_artboard_id, html)?;
                                    saved = true;
                                }
                                let ab = duplicate_artboard(&root_dir, &mut doc, &source_artboard_id)?;
                                let html = term_core::read_artboard_html(&root_dir, &doc.id, &ab.id)
                                    .unwrap_or_default();
                                let summary = summarize_artboard_html(&html);
                                Ok::<_, anyhow::Error>((doc.id, ab, html, summary))
                            })();
                            (duplicate, dirty_override.filter(|_| saved))
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        let (result, saved_source) = result;
                        if let Some(saved_source) = saved_source
                            && let Some(entry) = view.artboard_cache.get_mut(&source_key)
                        {
                            entry.mark_saved(saved_source);
                        }
                        match result {
                            Ok((d_id, ab, html, summary)) => {
                                if let Some(slot) = view.designs.iter_mut().find(|d| d.id == d_id)
                                    && !slot.artboards.iter().any(|existing| existing.id == ab.id)
                                {
                                    slot.artboards.push(ab.clone());
                                }
                                let key = (d_id.clone(), ab.id.clone());
                                view.artboard_cache.insert(
                                    key,
                                    CachedArtboard::from_loaded(html, summary),
                                );
                                if view.active_design_id.as_deref() == Some(d_id.as_str()) {
                                    view.selected_artboard_id = Some(ab.id.clone());
                                    view.active_item = ActiveItem::Artboard;
                                    view.selected_layer_id = None;
                                    view.sync_editor_from_selected_cache(cx);
                                }
                                view.set_notice(
                                    NoticeKind::Success,
                                    format!("Duplicated artboard as \"{}\"", ab.title),
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Duplicate artboard failed: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::SaveArtboard {
                design_id,
                artboard_id,
                artboard_title,
            } => {
                let key = (design_id.clone(), artboard_id.clone());
                let Some(html) = self.artboard_cache.get(&key).map(|c| c.html.clone()) else {
                    self.in_flight_saves = self.in_flight_saves.saturating_sub(1);
                    cx.notify();
                    return None;
                };
                self.sync_preview(&key, cx);
                let saved_snapshot = html.clone();
                Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            write_artboard_html(&root_dir, &design_id, &artboard_id, &html)
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.in_flight_saves = view.in_flight_saves.saturating_sub(1);
                        match res {
                            Ok(_) => {
                                if let Some(entry) = view.artboard_cache.get_mut(&key) {
                                    entry.mark_saved(saved_snapshot);
                                }
                                view.set_notice(
                                    NoticeKind::Success,
                                    format!("Saved \"{artboard_title}\""),
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Save failed: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::SetViewport {
                design_id,
                viewport,
            } => {
                Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { set_design_viewport(&root_dir, &design_id, viewport) })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        if let Err(err) = res {
                            view.set_notice(
                                NoticeKind::Danger,
                                format!("Failed to save viewport: {err}"),
                                cx,
                            );
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::DeleteDesign { id, title } => Some(cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { delete_design(&root_dir, &id).map(|_| id) })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    match res {
                        Ok(deleted_id) => {
                            let was_active =
                                view.active_design_id.as_deref() == Some(deleted_id.as_str());
                            view.designs.retain(|d| d.id != deleted_id);
                            view.artboard_cache
                                .retain(|(d_id, _), _| d_id != &deleted_id);
                            view.source_histories.retain(|(d_id, _), _| d_id != &deleted_id);
                            if view.source_editor_key.as_ref().is_some_and(|(d, _)| d == &deleted_id) {
                                view.source_editor_key = None;
                            }
                            if was_active {
                                view.active_design_id = view.designs.first().map(|d| d.id.clone());
                                view.selected_artboard_id = None;
                                view.selected_layer_id = None;
                                view.ensure_valid_artboard_selection();
                                view.sync_editor_from_selected_cache(cx);
                            }
                            view.set_notice(
                                NoticeKind::Info,
                                format!("Deleted design \"{title}\""),
                                cx,
                            );
                        }
                        Err(err) => {
                            view.set_notice(
                                NoticeKind::Danger,
                                format!("Failed to delete design: {err}"),
                                cx,
                            );
                        }
                    }
                    view.finish_io_op(cx);
                });
            })),
            DesignIoOp::DeleteArtboard {
                design_id,
                artboard_id,
                title,
            } => {
                let mut doc = self.designs.iter().find(|d| d.id == design_id).cloned()?;
                Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            delete_artboard(&root_dir, &mut doc, &artboard_id)?;
                            Ok::<_, anyhow::Error>((doc.id, artboard_id))
                        })
                        .await;
                    let _ = this.update(cx, |view, cx| {
                        match res {
                            Ok((d_id, deleted_ab_id)) => {
                                let was_selected = view.active_design_id.as_deref()
                                    == Some(d_id.as_str())
                                    && view.selected_artboard_id.as_deref()
                                        == Some(deleted_ab_id.as_str());
                                if let Some(slot) = view.designs.iter_mut().find(|d| d.id == d_id) {
                                    slot.artboards.retain(|a| a.id != deleted_ab_id);
                                }
                                let removed_key = (d_id, deleted_ab_id);
                                view.artboard_cache.remove(&removed_key);
                                view.source_histories.remove(&removed_key);
                                if view.source_editor_key.as_ref() == Some(&removed_key) {
                                    view.source_editor_key = None;
                                }
                                let prev_selected = view.selected_cache_key();
                                view.ensure_valid_artboard_selection();
                                if was_selected || prev_selected != view.selected_cache_key() {
                                    view.selected_layer_id = None;
                                    view.sync_editor_from_selected_cache(cx);
                                }
                                view.set_notice(
                                    NoticeKind::Info,
                                    format!("Deleted artboard \"{title}\""),
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Failed to delete artboard: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::ExportGallery { design_id } => {
                let Some(doc) = self.designs.iter().find(|d| d.id == design_id).cloned() else {
                    self.exporting = false;
                    cx.notify();
                    return None;
                };
                let mut dirty_writes: Vec<(String, String)> = doc
                    .artboards
                    .iter()
                    .filter_map(|ab| {
                        let entry = self.artboard_cache.get(&(doc.id.clone(), ab.id.clone()))?;
                        entry.is_dirty().then(|| (ab.id.clone(), entry.html.clone()))
                    })
                    .collect();
                Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let mut written = 0;
                            let result = (|| {
                                for (ab_id, html) in &dirty_writes {
                                    write_artboard_html(&root_dir, &doc.id, ab_id, html)?;
                                    written += 1;
                                }
                                export_standalone_gallery(&root_dir, &doc)
                            })();
                            dirty_writes.truncate(written);
                            (result, dirty_writes)
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.exporting = false;
                        let (result, written) = res;
                        for (ab_id, saved_html) in written {
                            if let Some(entry) = view.artboard_cache.get_mut(&(design_id.clone(), ab_id)) {
                                entry.mark_saved(saved_html);
                            }
                        }
                        match result {
                            Ok(path) => {
                                view.open_in_browser(path, "standalone gallery".to_string(), cx);
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Gallery export failed: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::ExportAndOpenInFigCraft {
                design_id,
                artboard_id,
                artboard_title,
            } => {
                let Some(doc) = self.designs.iter().find(|d| d.id == design_id).cloned() else {
                    self.exporting = false;
                    cx.notify();
                    return None;
                };
                let Some(ab) = doc.artboards.iter().find(|a| a.id == artboard_id).cloned() else {
                    self.exporting = false;
                    cx.notify();
                    return None;
                };
                let key = (design_id.clone(), artboard_id.clone());
                let cached_entry = self.artboard_cache.get(&key);
                let html = cached_entry.map(|c| c.html.clone()).unwrap_or_default();
                let is_dirty = cached_entry.is_some_and(CachedArtboard::is_dirty);

                Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let mut saved = false;
                            let result = (|| {
                                if is_dirty {
                                    write_artboard_html(&root_dir, &doc.id, &ab.id, &html)?;
                                    saved = true;
                                }
                                let svg_path = export_artboard_svg(&root_dir, &doc, &ab, &html)?;
                                let refreshed_mockups = discover_mockup_files(&root_dir);
                                let installed = is_figcraft_installed();
                                Ok::<_, anyhow::Error>((svg_path, refreshed_mockups, installed))
                            })();
                            (result, saved.then_some(html))
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.exporting = false;
                        let (result, saved_html) = res;
                        if let Some(saved_html) = saved_html
                            && let Some(entry) = view.artboard_cache.get_mut(&key)
                        {
                            entry.mark_saved(saved_html);
                        }
                        match result {
                            Ok((svg_path, refreshed_mockups, installed)) => {
                                view.mockup_files = refreshed_mockups;
                                view.figcraft_installed = installed;
                                view.launch_path_in_figcraft(
                                    &svg_path,
                                    format!("\"{artboard_title}\" SVG wireframe"),
                                    cx,
                                );
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("SVG export failed: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::FlushAndOpenArtboard {
                design_id,
                artboard_id,
                title,
            } => {
                let key = (design_id.clone(), artboard_id.clone());
                let dirty_html = self
                    .artboard_cache
                    .get(&key)
                    .filter(|c| c.is_dirty())
                    .map(|c| c.html.clone());
                let Some(html) = dirty_html else {
                    let path = artboard_html_path(&self.root_dir, &design_id, &artboard_id);
                    self.open_in_browser(path, title, cx);
                    return None;
                };
                self.in_flight_saves += 1;
                cx.notify();
                let saved_snapshot = html.clone();
                Some(cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            write_artboard_html(&root_dir, &design_id, &artboard_id, &html)
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.in_flight_saves = view.in_flight_saves.saturating_sub(1);
                        match res {
                            Ok(path) => {
                                if let Some(entry) = view.artboard_cache.get_mut(&key) {
                                    entry.mark_saved(saved_snapshot);
                                }
                                view.open_in_browser(path, title, cx);
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Save failed before opening browser: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
            DesignIoOp::FlushAndAskAgent {
                design_id,
                artboard_id,
                artboard_title,
                prompt,
                custom_request,
                source_html,
            } => {
                let key = (design_id.clone(), artboard_id.clone());
                // Layer IDs are positional, so a different draft can change their meaning.
                let Some(entry) = self
                    .artboard_cache
                    .get(&key)
                    .filter(|entry| entry.html == source_html)
                else {
                    self.agent_source_changed(&artboard_title, cx);
                    return None;
                };
                if !entry.is_dirty() {
                    cx.emit(DesignViewEvent::AskAgent {
                        cwd: self.root_dir.clone(),
                        prompt,
                        custom_request,
                    });
                    self.set_notice(
                        NoticeKind::Info,
                        format!("Sent design request for \"{artboard_title}\" to Emu"),
                        cx,
                    );
                    return None;
                }
                self.in_flight_saves += 1;
                cx.notify();
                Some(cx.spawn(async move |this, cx| {
                    let (res, saved_html) = cx
                        .background_executor()
                        .spawn(async move {
                            let res =
                                write_artboard_html(&root_dir, &design_id, &artboard_id, &source_html);
                            (res, source_html)
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.in_flight_saves = view.in_flight_saves.saturating_sub(1);
                        match res {
                            Ok(_) => {
                                let unchanged = view.artboard_cache.get_mut(&key).is_some_and(|entry| {
                                    let unchanged = entry.html == saved_html;
                                    entry.mark_saved(saved_html);
                                    unchanged
                                });
                                if unchanged {
                                    cx.emit(DesignViewEvent::AskAgent {
                                        cwd: view.root_dir.clone(),
                                        prompt,
                                        custom_request,
                                    });
                                    view.set_notice(
                                        NoticeKind::Info,
                                        format!("Saved & sent design request for \"{artboard_title}\" to Emu"),
                                        cx,
                                    );
                                } else {
                                    view.agent_source_changed(&artboard_title, cx);
                                }
                            }
                            Err(err) => {
                                view.set_notice(
                                    NoticeKind::Danger,
                                    format!("Save failed before sending to Emu: {err}"),
                                    cx,
                                );
                            }
                        }
                        view.finish_io_op(cx);
                    });
                }))
            }
        }
    }

    fn load_workspace_async(&mut self, seed_if_empty: bool, cx: &mut Context<Self>) {
        self.loading = true;
        let generation = self.bump_load_generation();
        self.enqueue_io(
            DesignIoOp::LoadWorkspace {
                seed_if_empty,
                generation,
            },
            cx,
        );
        cx.notify();
    }

    fn ensure_valid_artboard_selection(&mut self) {
        let Some(doc) = self.active_design() else {
            self.selected_artboard_id = None;
            return;
        };
        let valid = self
            .selected_artboard_id
            .as_deref()
            .is_some_and(|ab_id| doc.artboards.iter().any(|a| a.id == ab_id));
        if !valid {
            self.selected_artboard_id = doc.artboards.first().map(|a| a.id.clone());
        }
    }

    fn sync_editor_from_selected_cache(&mut self, cx: &mut Context<Self>) {
        let key = self.selected_cache_key();
        if self.source_editor_key == key
            && (key.is_some() || self.source_editor.read(cx).value().is_empty())
        {
            return;
        }
        self.webview_reload_nonce = self.webview_reload_nonce.wrapping_add(1);
        let html = self.selected_cached().map(|c| c.html.clone()).unwrap_or_default();
        let old_key = std::mem::replace(&mut self.source_editor_key, key.clone());
        let history = key.as_ref().and_then(|key| self.source_histories.remove(key));
        let previous = self.source_editor.update(cx, |ed, cx| {
            let previous = old_key.as_ref().and_then(|_| ed.take_history());
            ed.set_value_clean(html, cx);
            if let Some(history) = history {
                ed.restore_history(history);
            }
            previous
        });
        if let Some((old_key, previous)) = old_key.zip(previous) {
            self.source_histories.insert(old_key, previous);
        }
    }

    fn schedule_debounced_preview_sync(&mut self, key: ArtboardKey, cx: &mut Context<Self>) {
        self._preview_debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(PREVIEW_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sync_preview(&key, cx);
            });
        }));
    }

    fn sync_preview(&mut self, key: &ArtboardKey, cx: &mut Context<Self>) {
        if self.manual_preview {
            return;
        }
        self.refresh_preview(key, cx);
    }

    fn refresh_preview(&mut self, key: &ArtboardKey, cx: &mut Context<Self>) {
        if self
            .artboard_cache
            .get_mut(key)
            .is_some_and(CachedArtboard::refresh_preview)
            && matches!(self.active_item, ActiveItem::Artboard)
            && self.source_editor_key.as_ref() == Some(key)
        {
            self.selected_layer_id = None;
            self.webview_reload_nonce = self.webview_reload_nonce.wrapping_add(1);
            cx.notify();
        }
    }

    fn on_source_editor_changed(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.source_editor_key.clone() else {
            return;
        };
        let html = self.source_editor.read(cx).value();
        let Some(entry) = self.artboard_cache.get_mut(&key).filter(|entry| entry.html != html)
        else {
            return;
        };
        entry.edit(html.to_owned());
        self.selected_layer_id = None;
        if !self.manual_preview {
            self.schedule_debounced_preview_sync(key, cx);
        }
        cx.notify();
    }

    fn activate_artboard(&mut self) {
        if !matches!(self.active_item, ActiveItem::Artboard) {
            self.active_item = ActiveItem::Artboard;
            self.selected_layer_id = None;
            self.webview_reload_nonce = self.webview_reload_nonce.wrapping_add(1);
        }
    }

    fn select_design(&mut self, design_id: String, cx: &mut Context<Self>) {
        self.activate_artboard();
        self.left_rail_tab = LeftRailTab::Layers;
        if self.active_design_id.as_deref() == Some(design_id.as_str()) {
            popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
            cx.notify();
            return;
        }
        self.active_design_id = Some(design_id);
        self.selected_artboard_id = None;
        self.selected_layer_id = None;
        popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
        self.pending_delete = None;
        self.ensure_valid_artboard_selection();
        if let Some(key) = self.selected_cache_key() {
            self.sync_preview(&key, cx);
        }
        self.sync_editor_from_selected_cache(cx);
        cx.notify();
    }

    fn select_artboard(&mut self, artboard_id: String, cx: &mut Context<Self>) {
        self.activate_artboard();
        self.selected_artboard_id = Some(artboard_id);
        self.selected_layer_id = None;
        self.pending_delete = None;
        if let Some(key) = self.selected_cache_key() {
            self.sync_preview(&key, cx);
        }
        self.sync_editor_from_selected_cache(cx);
        cx.notify();
    }

    fn select_mockup(&mut self, file: &MockupFile, cx: &mut Context<Self>) {
        self.active_item = ActiveItem::Mockup(file.abs_path.clone());
        self.selected_layer_id = None;
        popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
        self.pending_delete = None;
        self.render_mode = RenderMode::LiveCanvas;
        self.webview_reload_nonce = self.webview_reload_nonce.wrapping_add(1);
        if matches!(file.kind, MockupFileKind::Svg | MockupFileKind::Html)
            && !self.mockup_asset_cache.contains_key(&file.abs_path)
        {
            self.loading_mockup = Some(file.abs_path.clone());
            self.enqueue_io(
                DesignIoOp::LoadMockupAsset {
                    path: file.abs_path.clone(),
                    kind: file.kind,
                },
                cx,
            );
        }
        cx.notify();
    }

    fn apply_token_preset(&mut self, preset: DesignTokenPreset, cx: &mut Context<Self>) {
        let Some(key) = self.selected_cache_key() else {
            return;
        };
        let Some(current) = self.artboard_cache.get(&key).map(|c| &c.html) else {
            return;
        };
        let updated = inject_design_tokens_into_html(current, preset);
        self.source_editor.update(cx, |ed, cx| {
            ed.replace_value_undoable(updated, cx);
        });
        self.on_source_editor_changed(cx);
        self.sync_preview(&key, cx);
        self.set_notice(
            NoticeKind::Success,
            format!("Applied {} tokens (⌘S to save)", preset.label()),
            cx,
        );
    }

    fn copy_text_with_notice(
        &mut self,
        text: String,
        label: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_notice(NoticeKind::Success, label, cx);
    }

    fn toggle_toolbar_popup(
        &mut self,
        target: ToolbarPopup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.toolbar_popup.take_press_was_open()
            || self.toolbar_popup.as_open() == Some(&target)
        {
            popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
            return;
        }
        self.toolbar_popup.open(target);
        self.hide_studio_webview();
        focus_parent_window_view(window);
        cx.notify();
    }

    fn toggle_create_prompt(
        &mut self,
        kind: CreatePromptKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.toolbar_popup.take_press_was_open()
            || self.toolbar_popup.as_open() == Some(&ToolbarPopup::CreatePrompt(kind))
        {
            self.close_create_prompt(window, cx);
            return;
        }
        self.open_create_prompt(kind, window, cx);
    }

    fn open_create_prompt(
        &mut self,
        kind: CreatePromptKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hide_studio_webview();
        focus_parent_window_view(window);
        self.toolbar_popup.open(ToolbarPopup::CreatePrompt(kind));
        self.pending_delete = None;
        self.create_title_input.update(cx, |input, cx| {
            input.clear(cx);
        });
        let handle = self.create_title_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn close_create_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
        self.canvas_tool = CanvasTool::Select;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn submit_create_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ToolbarPopup::CreatePrompt(kind)) = self.toolbar_popup.as_open().copied() else {
            return;
        };
        popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
        let raw = self.create_title_input.read(cx).value().trim().to_string();
        self.create_title_input.update(cx, |i, cx| i.clear(cx));
        self.canvas_tool = CanvasTool::Select;
        window.focus(&self.focus_handle, cx);

        match kind {
            CreatePromptKind::Design => self.create_new_design_async(raw, cx),
            CreatePromptKind::Artboard => self.add_artboard_async(raw, cx),
        }
    }

    fn create_new_design_async(&mut self, raw_title: String, cx: &mut Context<Self>) {
        self.bump_load_generation();
        self.enqueue_io(DesignIoOp::CreateDesign { raw_title }, cx);
    }

    fn add_artboard_async(&mut self, raw_title: String, cx: &mut Context<Self>) {
        let Some(design_id) = self.active_design().map(|d| d.id.clone()) else {
            self.create_new_design_async(raw_title, cx);
            return;
        };
        self.bump_load_generation();
        self.enqueue_io(
            DesignIoOp::AddArtboard {
                design_id,
                raw_title,
            },
            cx,
        );
    }

    fn duplicate_selected_artboard_async(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.active_design() else {
            return;
        };
        let Some(ab) = self.selected_artboard().or_else(|| doc.artboards.first()) else {
            return;
        };
        let design_id = doc.id.clone();
        let source_artboard_id = ab.id.clone();
        self.bump_load_generation();
        self.enqueue_io(
            DesignIoOp::DuplicateArtboard {
                design_id,
                source_artboard_id,
            },
            cx,
        );
    }

    fn save_selected_artboard(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.active_item, ActiveItem::Artboard) {
            return;
        }
        let Some(key) = self.selected_cache_key() else {
            return;
        };
        if !self.artboard_cache.contains_key(&key) {
            return;
        }
        let (design_id, artboard_id) = key;
        let artboard_title = self
            .selected_artboard()
            .map(|a| a.title.clone())
            .unwrap_or_else(|| artboard_id.clone());
        self.bump_load_generation();
        self.in_flight_saves += 1;
        self.enqueue_io(
            DesignIoOp::SaveArtboard {
                design_id,
                artboard_id,
                artboard_title,
            },
            cx,
        );
        cx.notify();
    }

    fn set_viewport_async(&mut self, viewport: DesignViewport, cx: &mut Context<Self>) {
        let Some(design_id) = self
            .active_design()
            .filter(|d| d.viewport != viewport)
            .map(|d| d.id.clone())
        else {
            return;
        };
        if let Some(slot) = self.designs.iter_mut().find(|d| d.id == design_id) {
            slot.viewport = viewport;
        }
        self.bump_load_generation();
        self.enqueue_io(
            DesignIoOp::SetViewport {
                design_id,
                viewport,
            },
            cx,
        );
        cx.notify();
    }

    fn confirm_pending_delete(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_delete.take() else {
            return;
        };
        self.bump_load_generation();

        match pending {
            PendingDelete::Design { id, title } => {
                self.enqueue_io(DesignIoOp::DeleteDesign { id, title }, cx);
            }
            PendingDelete::Artboard {
                design_id,
                artboard_id,
                title,
            } => {
                if !self.designs.iter().any(|d| d.id == design_id) {
                    cx.notify();
                    return;
                }
                self.enqueue_io(
                    DesignIoOp::DeleteArtboard {
                        design_id,
                        artboard_id,
                        title,
                    },
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn launch_path_in_figcraft(&mut self, path: &Path, label: String, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let (mut cmd, used_figcraft) = if self.figcraft_installed {
            let mut c = Command::new("open");
            c.arg("-a")
                .arg("/Applications/FigCraft.app")
                .arg("--")
                .arg(path);
            (c, true)
        } else {
            let mut c = Command::new("open");
            c.arg("--").arg(path);
            (c, false)
        };
        #[cfg(not(target_os = "macos"))]
        let (mut cmd, used_figcraft) = {
            let mut c = Command::new("xdg-open");
            c.arg(path);
            (c, false)
        };

        match cmd.spawn() {
            Ok(_) => {
                let target_app = if used_figcraft {
                    "FigCraft.app"
                } else {
                    "system viewer"
                };
                self.set_notice(
                    NoticeKind::Success,
                    format!("Exported & opened {label} in {target_app}"),
                    cx,
                );
            }
            Err(err) => {
                self.set_notice(
                    NoticeKind::Danger,
                    format!("Could not launch viewer: {err}"),
                    cx,
                );
            }
        }
    }

    fn open_current_in_figcraft(&mut self, cx: &mut Context<Self>) {
        if let Some(mockup) = self.selected_mockup().cloned() {
            self.launch_path_in_figcraft(&mockup.abs_path, mockup.name, cx);
            return;
        }
        if self.exporting {
            return;
        }
        let Some(doc) = self.active_design() else {
            return;
        };
        let Some(ab) = self.selected_artboard().or_else(|| doc.artboards.first()) else {
            return;
        };
        let design_id = doc.id.clone();
        let artboard_id = ab.id.clone();
        let artboard_title = ab.title.clone();
        self.exporting = true;
        self.bump_load_generation();
        self.enqueue_io(
            DesignIoOp::ExportAndOpenInFigCraft {
                design_id,
                artboard_id,
                artboard_title,
            },
            cx,
        );
        cx.notify();
    }

    fn open_in_browser(&mut self, path: PathBuf, label: String, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut c = Command::new("open");
            c.arg("--").arg(&path);
            c
        };
        #[cfg(not(target_os = "macos"))]
        let mut cmd = {
            let mut c = Command::new("xdg-open");
            c.arg(&path);
            c
        };
        match cmd.spawn() {
            Ok(_) => {
                self.set_notice(
                    NoticeKind::Success,
                    format!("Opened {label} ({})", path.display()),
                    cx,
                );
            }
            Err(err) => {
                self.set_notice(
                    NoticeKind::Danger,
                    format!("Could not open browser: {err}"),
                    cx,
                );
            }
        }
    }

    fn open_artboard_in_browser(
        &mut self,
        design_id: String,
        artboard_id: String,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let key = (design_id.clone(), artboard_id.clone());
        let is_dirty = self.artboard_cache.get(&key).is_some_and(CachedArtboard::is_dirty);
        if !is_dirty && !self.io_in_flight {
            let path = artboard_html_path(&self.root_dir, &design_id, &artboard_id);
            self.open_in_browser(path, title, cx);
            return;
        }
        if is_dirty {
            self.bump_load_generation();
        }
        self.enqueue_io(
            DesignIoOp::FlushAndOpenArtboard {
                design_id,
                artboard_id,
                title,
            },
            cx,
        );
    }

    fn export_and_open_gallery_async(&mut self, cx: &mut Context<Self>) {
        if self.exporting {
            return;
        }
        let Some(design_id) = self.active_design().map(|d| d.id.clone()) else {
            return;
        };
        self.exporting = true;
        self.bump_load_generation();
        self.enqueue_io(DesignIoOp::ExportGallery { design_id }, cx);
        cx.notify();
    }

    pub(super) fn agent_launched(&mut self, submitted: &str, cx: &mut Context<Self>) {
        // Keep any new instructions typed while Studio saved the artboard.
        if !submitted.is_empty() && self.agent_prompt_input.read(cx).value().trim() == submitted {
            self.agent_prompt_input.update(cx, |input, cx| input.clear(cx));
        }
    }

    fn agent_source_changed(&mut self, title: &str, cx: &mut Context<Self>) {
        self.set_notice(
            NoticeKind::Danger,
            format!("\"{title}\" changed before sending to Emu. Review the artboard and ask again."),
            cx,
        );
    }

    fn ask_agent_to_iterate(&mut self, cx: &mut Context<Self>) {
        let custom_request = self.agent_prompt_input.read(cx).value().trim().to_string();

        if let Some(mockup) = self.selected_mockup().cloned() {
            let prompt = format!(
                "Workspace mockup: {}\n\nRequest: {}",
                mockup.rel_path,
                if custom_request.is_empty() { "Polish the mockup." } else { &custom_request },
            );
            cx.emit(DesignViewEvent::AskAgent {
                cwd: self.root_dir.clone(),
                prompt,
                custom_request,
            });
            self.set_notice(
                NoticeKind::Info,
                format!("Sent request for \"{}\" to Emu", mockup.name),
                cx,
            );
            return;
        }

        let Some(key) = self.selected_cache_key() else {
            return;
        };
        let Some(artboard_title) = self.selected_artboard().map(|ab| ab.title.clone()) else {
            return;
        };
        let Some(entry) = self.artboard_cache.get(&key) else {
            self.agent_source_changed(&artboard_title, cx);
            return;
        };
        let (design_id, artboard_id) = key;
        let is_dirty = entry.is_dirty();
        let layer_id = self
            .selected_layer_id
            .as_deref()
            .filter(|id| {
                entry.preview_html == entry.html && entry.layers.iter().any(|layer| layer.id == *id)
            });
        let prompt = design_agent_prompt(&design_id, &artboard_id, layer_id, &custom_request);

        if !is_dirty && !self.io_in_flight {
            cx.emit(DesignViewEvent::AskAgent {
                cwd: self.root_dir.clone(),
                prompt,
                custom_request,
            });
            self.set_notice(
                NoticeKind::Info,
                format!("Sent design request for \"{artboard_title}\" to Emu"),
                cx,
            );
            return;
        }
        let source_html = entry.html.clone();
        if is_dirty {
            self.bump_load_generation();
        }
        self.enqueue_io(
            DesignIoOp::FlushAndAskAgent {
                design_id,
                artboard_id,
                artboard_title,
                prompt,
                custom_request,
                source_html,
            },
            cx,
        );
    }

    fn preview_matches_layers(&self) -> bool {
        if !matches!(self.active_item, ActiveItem::Artboard) {
            return true;
        }
        self.selected_cached()
            .is_some_and(|entry| entry.preview_html == entry.html)
    }

    fn handle_canvas_input(&mut self, message: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((signature, input)) = CanvasInput::parse(message) else {
            return;
        };
        let Some(loaded) = self.loaded_canvas.get() else {
            return;
        };
        if signature != loaded.signature
            || loaded.mode != self.render_mode
            || loaded.revision != self.webview_reload_nonce
            || (input != CanvasInput::Ready && (!self.host_visible.get() || self.has_active_overlay()))
        {
            return;
        }

        match input {
            CanvasInput::Ready => {
                // A zoom command can arrive before the new wrapper installs its handler.
                self.sync_canvas_zoom(signature);
                let layer = (self.render_mode == RenderMode::LiveCanvas
                    && self.preview_matches_layers())
                    .then_some(self.selected_layer_id.as_deref())
                    .flatten();
                if let Some(webview) = self.studio_webview.borrow().as_ref() {
                    webview.eval_js(&set_layer_script(signature, layer));
                }
            }
            CanvasInput::Focus => cx.emit(DesignViewEvent::Focused(self.pane_id)),
            CanvasInput::Select(layer) if self.render_mode == RenderMode::LiveCanvas => {
                focus_parent_window_view(window);
                window.focus(&self.focus_handle, cx);
                cx.emit(DesignViewEvent::Focused(self.pane_id));
                if self.preview_matches_layers() {
                    if let Some(id) = layer {
                        if self.active_layers().iter().any(|layer| layer.id == id) {
                            self.left_rail_tab = LeftRailTab::Layers;
                            self.layers_section_open = true;
                            self.layers_frame_expanded = true;
                            self.select_layer(id.to_owned(), true, cx);
                        }
                    } else if self.selected_layer_id.take().is_some() {
                        cx.notify();
                    }
                }
            }
            CanvasInput::Select(_) => {}
            CanvasInput::Escape => {
                focus_parent_window_view(window);
                window.focus(&self.focus_handle, cx);
                self.escape_canvas(cx);
            }
            CanvasInput::Frame => self.open_frame_prompt(window, cx),
        }
    }

    fn set_canvas_zoom(&mut self, zoom: CanvasZoom) {
        if self.canvas_zoom != zoom {
            self.canvas_zoom = zoom;
            if let Some(document) = self.loaded_canvas.get() {
                self.sync_canvas_zoom(document.signature);
            }
        }
    }

    fn sync_canvas_zoom(&self, signature: u64) {
        if let Some(webview) = self.studio_webview.borrow().as_ref() {
            let scale = studio_zoom_js(self.canvas_zoom);
            webview.eval_js(&format!(r#"window.studioSetZoom?.("{signature}", {scale})"#));
        }
    }

    fn set_render_mode(&mut self, mode: RenderMode, cx: &mut Context<Self>) {
        if self.render_mode == mode {
            return;
        }
        self.render_mode = mode;
        self.webview_reload_nonce = self.webview_reload_nonce.wrapping_add(1);
        if !mode.uses_native_canvas() {
            self.hide_studio_webview();
        }
        cx.notify();
    }

    fn escape_canvas(&mut self, cx: &mut Context<Self>) -> bool {
        if self.render_mode == RenderMode::Preview {
            self.set_render_mode(RenderMode::LiveCanvas, cx);
        } else if self.selected_layer_id.take().is_some() {
            cx.notify();
        } else {
            return false;
        }
        true
    }

    fn open_frame_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas_tool = CanvasTool::Frame;
        self.open_create_prompt(CreatePromptKind::Artboard, window, cx);
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.platform
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.control
            && keystroke.key.eq_ignore_ascii_case("z")
            && self.focus_handle.is_focused(window)
            && matches!(self.active_item, ActiveItem::Artboard)
        {
            self.source_editor.update(cx, |editor, cx| {
                if keystroke.modifiers.shift {
                    editor.redo(cx);
                } else {
                    editor.undo(cx);
                }
            });
            self.on_source_editor_changed(cx);
            cx.stop_propagation();
            return;
        }
        if keystroke.modifiers.platform
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.control
            && !keystroke.modifiers.shift
        {
            if keystroke.key.eq_ignore_ascii_case("s") {
                self.save_selected_artboard(cx);
                cx.stop_propagation();
                return;
            }
            if keystroke.key == "=" || keystroke.key == "+" {
                self.set_canvas_zoom(self.canvas_zoom.zoom_in());
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if keystroke.key == "-" {
                self.set_canvas_zoom(self.canvas_zoom.zoom_out());
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if keystroke.key == "0" {
                self.set_canvas_zoom(CanvasZoom::Fit);
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }

        if keystroke.key == "escape" {
            if self.pending_delete.is_some() {
                self.pending_delete = None;
                cx.notify();
                cx.stop_propagation();
            } else if matches!(
                self.toolbar_popup.as_open(),
                Some(ToolbarPopup::CreatePrompt(_))
            ) {
                self.close_create_prompt(window, cx);
                cx.stop_propagation();
            } else if self.toolbar_popup.is_open() {
                popover::close_popup(self, cx, |v| &mut v.toolbar_popup);
                cx.stop_propagation();
            } else if self.escape_canvas(cx) {
                cx.stop_propagation();
            }
            return;
        }

        // Single-key FigCraft canvas shortcuts only when the workbench itself has focus
        // (never steal keys while typing in source editor, AI prompt, or create input).
        let no_mods = !keystroke.modifiers.platform
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift;
        if no_mods && self.focus_handle.is_focused(window) && !self.toolbar_popup.is_open() {
            if keystroke.key.eq_ignore_ascii_case("v") {
                self.canvas_tool = CanvasTool::Select;
                self.set_render_mode(RenderMode::LiveCanvas, cx);
                cx.notify();
                cx.stop_propagation();
            } else if keystroke.key.eq_ignore_ascii_case("f") {
                self.open_frame_prompt(window, cx);
                cx.stop_propagation();
            }
        }
    }

    // -------------------------------------------------------------------------
    // Popovers (all hide WKWebView while open to preserve macOS Z-order)
    // -------------------------------------------------------------------------

    fn render_design_picker_popover(
        &self,
        bt: &BezelTheme,
        pane_key: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let accent = figcraft_accent(bt);

        let design_items: Vec<AnyElement> = self
            .designs
            .iter()
            .enumerate()
            .map(|(idx, doc)| {
                let active = matches!(self.active_item, ActiveItem::Artboard)
                    && self.active_design_id.as_deref() == Some(doc.id.as_str());
                let is_confirming = matches!(
                    &self.pending_delete,
                    Some(PendingDelete::Design { id, .. }) if id == &doc.id
                );
                let doc_id = doc.id.clone();
                let doc_id_del = doc.id.clone();
                let doc_title_del = doc.title.clone();

                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        popover::menu_row(bt, active, None)
                            .id(SharedString::from(format!(
                                "ds-picker-item-{pane_key}-{idx}"
                            )))
                            .justify_between()
                            .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_design(doc_id.clone(), cx);
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(bt.text)
                                            .truncate()
                                            .child(doc.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_family(font_mono.clone())
                                            .text_color(bt.text_faint)
                                            .child(format!(
                                                "{} · {} screen{}",
                                                viewport_short_label(doc.viewport),
                                                doc.artboards.len(),
                                                if doc.artboards.len() == 1 { "" } else { "s" }
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .flex_none()
                                    .when(active, |el| {
                                        el.child(
                                            bicons::icon(glyph::Check)
                                                .size(px(12.5))
                                                .text_color(accent),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "ds-picker-del-{pane_key}-{idx}"
                                            )))
                                            .size(px(20.0))
                                            .rounded(px(5.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.pending_delete = Some(PendingDelete::Design {
                                                    id: doc_id_del.clone(),
                                                    title: doc_title_del.clone(),
                                                });
                                                cx.notify();
                                            }))
                                            .child(
                                                bicons::icon(glyph::Trash)
                                                    .size(px(10.5))
                                                    .text_color(bt.text_faint),
                                            ),
                                    ),
                            ),
                    )
                    .when(is_confirming, |el| {
                        el.child(self.render_delete_confirm_row(
                            format!("ds-picker-cfm-{pane_key}-{idx}"),
                            "Delete design?",
                            bt,
                            cx,
                        ))
                    })
                    .into_any_element()
            })
            .collect();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("ds-picker-popover-card", pane_key))
                .w(px(276.0))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(popover::menu_heading(bt, "Designs"))
                .when(design_items.is_empty(), |el| {
                    el.child(popover::menu_note(bt, "No designs yet"))
                })
                .children(design_items)
                .child(popover::divider(bt))
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("ds-picker-new-design", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_create_prompt(CreatePromptKind::Design, window, cx);
                        }))
                        .child(
                            bicons::icon(glyph::FolderPlus)
                                .size(px(13.0))
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(bt.text)
                                .child("New Design…"),
                        ),
                ),
            |v| &mut v.toolbar_popup,
            cx,
        );

        popover::anchored_menu_below(
            format!("ds-picker-pop-{pane_key}"),
            card.into_any_element(),
            self.toolbar_popup.closing_since(),
        )
    }

    fn render_zoom_menu_popover(
        &self,
        bt: &BezelTheme,
        pane_key: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let accent = figcraft_accent(bt);
        let font_mono = ui_font_mono(bt);

        let rows: Vec<AnyElement> = CanvasZoom::ALL
            .iter()
            .enumerate()
            .map(|(idx, &z)| {
                let active = self.canvas_zoom == z;
                popover::menu_row(bt, active, None)
                    .id(SharedString::from(format!("ds-zoom-opt-{pane_key}-{idx}")))
                    .justify_between()
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_canvas_zoom(z);
                        popover::close_popup(this, cx, |v| &mut v.toolbar_popup);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .font_family(font_mono.clone())
                            .text_size(px(11.5))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { bt.text } else { bt.text_muted })
                            .child(if z == CanvasZoom::Fit {
                                "Zoom to Fit"
                            } else {
                                z.label()
                            }),
                    )
                    .when(active, |el| {
                        el.child(bicons::icon(glyph::Check).size(px(12.0)).text_color(accent))
                    })
                    .into_any_element()
            })
            .collect();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("ds-zoom-popover-card", pane_key))
                .w(px(156.0))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(popover::menu_heading(bt, "Canvas Zoom"))
                .children(rows),
            |v| &mut v.toolbar_popup,
            cx,
        );

        popover::anchored_menu_below_end(
            format!("ds-zoom-pop-{pane_key}"),
            card.into_any_element(),
            self.toolbar_popup.closing_since(),
        )
    }

    fn render_create_prompt_popover(
        &self,
        kind: CreatePromptKind,
        bt: &BezelTheme,
        pane_key: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (heading, button_text) = match kind {
            CreatePromptKind::Design => ("New Design", "Create"),
            CreatePromptKind::Artboard => ("New Artboard Frame", "Add Frame"),
        };

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("ds-create-popover-card", pane_key))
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
                        .child(
                            div()
                                .text_style(TextStyle::Body)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(heading),
                        )
                        .child(popover::kbd_hint(bt, "Esc")),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(28.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .bg(bt.input_bg)
                        .border_1()
                        .border_color(bt.border_strong)
                        .flex()
                        .items_center()
                        .child(self.create_title_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(6.0))
                        .child(
                            bt.button("Cancel", ButtonStyle::Ghost, None)
                                .id(("ds-create-cancel", pane_key))
                                .h(px(26.0))
                                .px(px(9.0))
                                .text_size(px(11.5))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_create_prompt(window, cx);
                                })),
                        )
                        .child(
                            bt.button(button_text, ButtonStyle::Prominent, None)
                                .id(("ds-create-submit", pane_key))
                                .h(px(26.0))
                                .px(px(11.0))
                                .text_size(px(11.5))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.submit_create_prompt(window, cx);
                                })),
                        ),
                ),
            |v| &mut v.toolbar_popup,
            cx,
        );

        popover::anchored_menu_below(
            format!("ds-create-pop-{pane_key}"),
            card.into_any_element(),
            self.toolbar_popup.closing_since(),
        )
    }

    fn render_export_menu_popover(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        pane_key: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        let has_doc = active_doc.is_some();
        let can_export_svg = !self.exporting && (selected_mockup.is_some() || has_doc);
        let can_export_gallery = !self.exporting && has_doc;
        let active_ab_target = selected_mockup
            .is_none()
            .then(|| active_doc.zip(self.selected_artboard()))
            .flatten()
            .map(|(doc, ab)| (doc.id.clone(), ab.id.clone(), ab.title.clone()));

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id(("ds-export-popover-card", pane_key))
                .w(px(228.0))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(popover::menu_heading(bt, "Export"))
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("ds-exp-svg", pane_key))
                        .when(!can_export_svg, |el| el.opacity(0.4).cursor_default())
                        .when(can_export_svg, |el| {
                            el.hover(move |s| s.bg(hover_bg)).on_click(cx.listener(
                                |this, _, _, cx| {
                                    popover::close_popup(this, cx, |v| &mut v.toolbar_popup);
                                    this.open_current_in_figcraft(cx);
                                },
                            ))
                        })
                        .child(
                            bicons::icon(glyph::Download)
                                .size(px(13.0))
                                .text_color(bt.text_muted),
                        )
                        .child(if selected_mockup.is_some() {
                            "Open Mockup in Viewer"
                        } else if self.figcraft_installed {
                            "SVG Wireframe → FigCraft"
                        } else {
                            "Export SVG Wireframe"
                        }),
                )
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("ds-exp-gallery", pane_key))
                        .when(!can_export_gallery, |el| el.opacity(0.4).cursor_default())
                        .when(can_export_gallery, |el| {
                            el.hover(move |s| s.bg(hover_bg)).on_click(cx.listener(
                                |this, _, _, cx| {
                                    popover::close_popup(this, cx, |v| &mut v.toolbar_popup);
                                    this.export_and_open_gallery_async(cx);
                                },
                            ))
                        })
                        .child(
                            bicons::icon(glyph::ExternalLink)
                                .size(px(13.0))
                                .text_color(bt.text_muted),
                        )
                        .child("Export HTML Gallery ↗"),
                )
                .when_some(active_ab_target, |el, (d_id, a_id, title)| {
                    el.child(
                        popover::menu_row(bt, false, None)
                            .id(("ds-exp-browser", pane_key))
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                popover::close_popup(this, cx, |v| &mut v.toolbar_popup);
                                this.open_artboard_in_browser(
                                    d_id.clone(),
                                    a_id.clone(),
                                    title.clone(),
                                    cx,
                                );
                            }))
                            .child(
                                bicons::icon(glyph::Globe)
                                    .size(px(13.0))
                                    .text_color(bt.text_muted),
                            )
                            .child("Open HTML in Browser"),
                    )
                })
                .child(popover::divider(bt))
                .child(popover::menu_heading(bt, "Workspace"))
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("ds-exp-new-ab", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_create_prompt(CreatePromptKind::Artboard, window, cx);
                        }))
                        .child(
                            bicons::icon(glyph::Frame)
                                .size(px(13.0))
                                .text_color(bt.text_muted),
                        )
                        .child("New Artboard Frame…"),
                )
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("ds-exp-new-design", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_create_prompt(CreatePromptKind::Design, window, cx);
                        }))
                        .child(
                            bicons::icon(glyph::FolderPlus)
                                .size(px(13.0))
                                .text_color(bt.text_muted),
                        )
                        .child("New Design…"),
                )
                .child(
                    popover::menu_row(bt, false, None)
                        .id(("ds-exp-reload", pane_key))
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, _, cx| {
                            popover::close_popup(this, cx, |v| &mut v.toolbar_popup);
                            this.refresh_designs(cx);
                        }))
                        .child(
                            bicons::icon(glyph::RefreshCw)
                                .size(px(13.0))
                                .text_color(bt.text_muted),
                        )
                        .child("Reload from Disk"),
                ),
            |v| &mut v.toolbar_popup,
            cx,
        );

        popover::anchored_menu_below_end(
            format!("ds-export-pop-{pane_key}"),
            card.into_any_element(),
            self.toolbar_popup.closing_since(),
        )
    }

    // -------------------------------------------------------------------------
    // 1. Minimal 36px FigCraft Top File Bar
    // -------------------------------------------------------------------------

    fn render_top_toolbar(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let accent = figcraft_accent(bt);
        let hover_bg = bt.element_hover;
        let rail_open = self.is_rail_open();
        let inspector_open = self.is_inspector_open();
        let compact = self.is_compact_topbar();
        let narrow = self.is_narrow_pane();

        let doc_title = if let Some(mockup) = selected_mockup {
            mockup.name.clone()
        } else if let Some(doc) = active_doc {
            doc.title.clone()
        } else {
            "Design Studio".to_string()
        };

        let artboard_crumb: Option<String> = if let Some(mockup) = selected_mockup {
            Some(mockup.kind.label().to_string())
        } else if let Some(doc) = active_doc {
            let ab_title = self
                .selected_artboard()
                .map(|a| a.title.as_str())
                .unwrap_or("Canvas");
            let (vw, vh) = doc.viewport.dimensions();
            Some(format!("{ab_title} · {vw}×{vh}"))
        } else {
            None
        };

        let design_picker_open =
            matches!(self.toolbar_popup.as_open(), Some(ToolbarPopup::DesignPicker));
        let design_picker_showing =
            matches!(self.toolbar_popup.get(), Some(ToolbarPopup::DesignPicker));
        let zoom_menu_open = matches!(self.toolbar_popup.as_open(), Some(ToolbarPopup::ZoomMenu));
        let zoom_menu_showing = matches!(self.toolbar_popup.get(), Some(ToolbarPopup::ZoomMenu));
        let export_menu_open =
            matches!(self.toolbar_popup.as_open(), Some(ToolbarPopup::ExportMenu));
        let export_menu_showing =
            matches!(self.toolbar_popup.get(), Some(ToolbarPopup::ExportMenu));
        let create_prompt_showing = match self.toolbar_popup.get() {
            Some(ToolbarPopup::CreatePrompt(kind)) => Some(*kind),
            _ => None,
        };

        // Left: Sidebar toggle + Design switcher + subtle active artboard crumb
        let picker_btn = popover::trigger_press_matching(
            bt.ghost(("ds-picker-btn", pane_key))
                .h(px(24.0))
                .px(px(7.0))
                .gap(px(5.0))
                .max_w(px(190.0))
                .rounded(px(6.0))
                .when(design_picker_open, |el| el.bg(bt.element_active))
                .tooltip(|window, cx| Tooltip::text("Switch design or create new", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_toolbar_popup(ToolbarPopup::DesignPicker, window, cx);
                }))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bt.text)
                        .truncate()
                        .child(doc_title),
                )
                .child(
                    bicons::icon(if design_picker_open {
                        glyph::ChevronUp
                    } else {
                        glyph::ChevronDown
                    })
                    .size(px(11.0))
                    .text_color(bt.text_faint),
                ),
            |v| &mut v.toolbar_popup,
            |p| matches!(p, ToolbarPopup::DesignPicker),
            cx,
        );

        let design_switcher = div()
            .relative()
            .min_w_0()
            .child(picker_btn)
            .when(design_picker_showing, |el| {
                el.child(self.render_design_picker_popover(bt, pane_key, cx))
            })
            .when_some(create_prompt_showing, |el, kind| {
                el.child(self.render_create_prompt_popover(kind, bt, pane_key, cx))
            });

        let show_preview = native_preview_available(selected_mockup);
        let mode_pills = div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .flex_none()
            .children(
                [
                    RenderMode::LiveCanvas,
                    RenderMode::Preview,
                    RenderMode::Wireframe,
                    RenderMode::Gallery,
                ]
                .into_iter()
                .filter(|&mode| mode != RenderMode::Preview || show_preview)
                .map(|mode| {
                    let active = self.render_mode == mode;
                    div()
                        .id(SharedString::from(format!(
                            "ds-mode-{pane_key}-{}",
                            mode.label()
                        )))
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { bt.text } else { bt.text_muted })
                        .when(active, |el| el.bg(bt.element_active))
                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_render_mode(mode, cx);
                        }))
                        .child(mode.label())
                }),
            );

        // Right: Device quick pills (Desktop / Tablet / Mobile), Zoom (- / readout / +), Export, Inspector toggle
        let active_vp = active_doc
            .map(|d| d.viewport)
            .unwrap_or(DesignViewport::Desktop);
        let show_vp_pills = !compact && selected_mockup.is_none() && active_doc.is_some();

        let vp_pills = show_vp_pills.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(1.0))
                .flex_none()
                .children(
                    [
                        (DesignViewport::Desktop, "Desktop"),
                        (DesignViewport::Tablet, "Tablet"),
                        (DesignViewport::Phone, "Mobile"),
                    ]
                    .into_iter()
                    .map(|(vp, label)| {
                        let active = active_vp == vp
                            || (vp == DesignViewport::Desktop
                                && active_vp == DesignViewport::Laptop);
                        div()
                            .id(SharedString::from(format!("ds-top-vp-{pane_key}-{label}")))
                            .h(px(22.0))
                            .px(px(7.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { accent } else { bt.text_muted })
                            .when(active, |el| el.bg(accent.opacity(0.14)))
                            .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                            .tooltip(move |window, cx| {
                                Tooltip::text(
                                    format!("{label} ({})", vp.dimension_label()),
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_viewport_async(vp, cx);
                            }))
                            .child(label)
                    }),
                )
        });

        let zoom_readout_btn = popover::trigger_press_matching(
            bt.ghost(("ds-zoom-readout", pane_key))
                .h(px(22.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .gap(px(3.0))
                .when(zoom_menu_open, |el| el.bg(bt.element_active))
                .tooltip(|window, cx| Tooltip::text("Canvas zoom preset (⌘0 for Fit)", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_toolbar_popup(ToolbarPopup::ZoomMenu, window, cx);
                }))
                .child(
                    div()
                        .font_family(font_mono.clone())
                        .text_size(px(10.5))
                        .text_color(bt.text)
                        .child(self.canvas_zoom.label()),
                )
                .child(
                    bicons::icon(glyph::ChevronDown)
                        .size(px(9.5))
                        .text_color(bt.text_faint),
                ),
            |v| &mut v.toolbar_popup,
            |p| matches!(p, ToolbarPopup::ZoomMenu),
            cx,
        );

        let zoom_cluster = div()
            .flex()
            .items_center()
            .gap(px(1.0))
            .flex_none()
            .child(
                bt.ghost(("ds-zoom-out-top", pane_key))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::text("Zoom out (⌘-)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_canvas_zoom(this.canvas_zoom.zoom_out());
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::Minus)
                            .size(px(11.0))
                            .text_color(bt.text_muted),
                    ),
            )
            .child(
                div()
                    .relative()
                    .child(zoom_readout_btn)
                    .when(zoom_menu_showing, |el| {
                        el.child(self.render_zoom_menu_popover(bt, pane_key, cx))
                    }),
            )
            .child(
                bt.ghost(("ds-zoom-in-top", pane_key))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::text("Zoom in (⌘+)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_canvas_zoom(this.canvas_zoom.zoom_in());
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::Plus)
                            .size(px(11.0))
                            .text_color(bt.text_muted),
                    ),
            );

        let export_btn = popover::trigger_press_matching(
            bt.ghost(("ds-export-btn", pane_key))
                .h(px(24.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .gap(px(4.5))
                .when(export_menu_open, |el| el.bg(bt.element_active))
                .tooltip(|window, cx| Tooltip::text("Export SVG wireframe, HTML gallery, or reload", window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_toolbar_popup(ToolbarPopup::ExportMenu, window, cx);
                }))
                .child(
                    bicons::icon(glyph::Download)
                        .size(px(12.0))
                        .text_color(bt.text_muted),
                )
                .when(!narrow, |el| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(if self.exporting { "Exporting…" } else { "Export" }),
                    )
                }),
            |v| &mut v.toolbar_popup,
            |p| matches!(p, ToolbarPopup::ExportMenu),
            cx,
        );
        let export_trigger = div()
            .relative()
            .flex_none()
            .child(export_btn)
            .when(export_menu_showing, |el| {
                el.child(self.render_export_menu_popover(
                    active_doc,
                    selected_mockup,
                    bt,
                    pane_key,
                    cx,
                ))
            });

        div()
            .w_full()
            .h(px(36.0))
            .px(px(10.0))
            .flex_none()
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            // Left: Sidebar toggle + Design switcher + subtle active artboard crumb
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        bt.ghost(("ds-rail-toggle", pane_key))
                            .size(px(24.0))
                            .rounded(px(6.0))
                            .justify_center()
                            .flex_none()
                            .when(rail_open, |el| el.bg(bt.element_active))
                            .tooltip(|window, cx| {
                                Tooltip::text("Toggle Pages & Layers Sidebar", window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_rail(cx);
                            }))
                            .child(
                                bicons::icon(glyph::PanelLeft)
                                    .size(px(13.0))
                                    .text_color(if rail_open { bt.text } else { bt.text_muted }),
                            ),
                    )
                    .child(design_switcher)
                    .when(!narrow, |el| {
                        el.when_some(artboard_crumb, |el, crumb| {
                            el.child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(bt.text_faint)
                                            .child("/"),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .font_family(font_mono)
                                            .text_size(px(10.5))
                                            .text_color(bt.text_faint)
                                            .truncate()
                                            .child(crumb),
                                    )
                                    .when(self.is_selected_dirty(), |el| {
                                        el.child(status_dot(bt.warning))
                                    }),
                            )
                        })
                    }),
            )
            // Center: Clean borderless stage mode pills
            .child(mode_pills)
            // Right: Viewport quick pills, Zoom cluster, Export popover, Inspector toggle
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .flex_none()
                    .children(vp_pills)
                    .when(show_vp_pills, |el| {
                        el.child(div().w(px(1.0)).h(px(14.0)).bg(bt.border_faint))
                    })
                    .child(zoom_cluster)
                    .child(div().w(px(1.0)).h(px(14.0)).bg(bt.border_faint))
                    .child(export_trigger)
                    .child(
                        bt.ghost(("ds-insp-toggle", pane_key))
                            .size(px(24.0))
                            .rounded(px(6.0))
                            .justify_center()
                            .when(inspector_open, |el| el.bg(bt.element_active))
                            .tooltip(|window, cx| {
                                Tooltip::text("Toggle Design Inspector", window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_inspector(window, cx);
                            }))
                            .child(
                                bicons::icon(glyph::PanelRight)
                                    .size(px(13.0))
                                    .text_color(if inspector_open {
                                        bt.text
                                    } else {
                                        bt.text_muted
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // 2. Left FigCraft `Pages & Layers` Panel (236px, resizable 180..=340px)
    // -------------------------------------------------------------------------

    fn render_left_rail(
        &self,
        active_doc: Option<&DesignDoc>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_rail_open() {
            return None;
        }
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let accent = figcraft_accent(bt);
        let hover_bg = bt.element_hover;

        let files_label = if self.mockup_files.is_empty() {
            "Files".to_string()
        } else {
            format!("Files ({})", self.mockup_files.len())
        };

        let tab_bar = div()
            .h(px(34.0))
            .px(px(10.0))
            .flex_none()
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .gap(px(14.0))
            .children(
                [
                    (LeftRailTab::Layers, SharedString::from("Layers")),
                    (LeftRailTab::Files, SharedString::from(files_label)),
                ]
                .into_iter()
                .map(|(tab, label)| {
                    let active = self.left_rail_tab == tab;
                    div()
                        .id(SharedString::from(format!("ds-rail-tab-{pane_key}-{label}")))
                        .h_full()
                        .flex()
                        .items_center()
                        .relative()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { bt.text } else { bt.text_muted })
                        .when(!active, |el| el.hover(move |s| s.text_color(bt.text)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.left_rail_tab = tab;
                            cx.notify();
                        }))
                        .child(label)
                        .when(active, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .h(px(2.0))
                                    .rounded_full()
                                    .bg(accent),
                            )
                        })
                }),
            )
            .child(div().flex_1())
            .when(self.left_rail_tab == LeftRailTab::Files, |el| {
                el.child(
                    div()
                        .id(("ds-files-rescan-hdr", pane_key))
                        .size(px(22.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .tooltip(|window, cx| {
                            Tooltip::text(
                                "Rescan docs/mockups, designs, and .term-emu/designs",
                                window,
                                cx,
                            )
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_designs(cx);
                        }))
                        .child(
                            bicons::icon(glyph::RefreshCw)
                                .size(px(11.5))
                                .text_color(bt.text_muted),
                        ),
                )
            });

        let body: AnyElement = match self.left_rail_tab {
            LeftRailTab::Layers => self.render_pages_and_layers_rail(active_doc, bt, cx),
            LeftRailTab::Files => self.render_files_rail(bt, cx),
        };

        Some(
            div()
                .w(px(self.left_rail_width))
                .h_full()
                .flex_none()
                .bg(bt.surface)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(tab_bar)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_pages_and_layers_rail(
        &self,
        active_doc: Option<&DesignDoc>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let accent = figcraft_accent(bt);

        let artboard_rows: Vec<AnyElement> = active_doc
            .map(|doc| {
                let (vw, vh) = doc.viewport.dimensions();
                let dim_badge = format!("{vw}×{vh}");
                doc.artboards
                    .iter()
                    .map(|ab| {
                        let is_selected = matches!(self.active_item, ActiveItem::Artboard)
                            && self.selected_artboard_id.as_deref() == Some(ab.id.as_str());
                        let is_confirming = matches!(
                            &self.pending_delete,
                            Some(PendingDelete::Artboard { design_id, artboard_id, .. })
                                if design_id == &doc.id && artboard_id == &ab.id
                        );
                        let is_dirty = self
                            .artboard_cache
                            .get(&(doc.id.clone(), ab.id.clone()))
                            .is_some_and(CachedArtboard::is_dirty);

                        let ab_id = ab.id.clone();
                        let design_id_del = doc.id.clone();
                        let ab_id_del = ab.id.clone();
                        let ab_title_del = ab.title.clone();

                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "rail-page-{pane_key}-{}-{}",
                                        doc.id, ab.id
                                    )))
                                    .w_full()
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .cursor_pointer()
                                    .when(is_selected, |el| el.bg(accent.opacity(0.14)))
                                    .when(!is_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_artboard(ab_id.clone(), cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::Frame)
                                            .size(px(12.0))
                                            .text_color(if is_selected {
                                                accent
                                            } else {
                                                bt.text_faint
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(if is_selected {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::NORMAL
                                                    })
                                                    .text_color(if is_selected {
                                                        bt.text
                                                    } else {
                                                        bt.text_muted
                                                    })
                                                    .truncate()
                                                    .child(ab.title.clone()),
                                            )
                                            .when(is_dirty, |el| el.child(status_dot(bt.warning))),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(font_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(bt.text_faint)
                                            .child(dim_badge.clone()),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "rail-page-del-{pane_key}-{}-{}",
                                                doc.id, ab.id
                                            )))
                                            .size(px(18.0))
                                            .rounded(px(4.0))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(hover_bg))
                                            .tooltip(|window, cx| {
                                                Tooltip::text("Delete artboard", window, cx)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.pending_delete =
                                                    Some(PendingDelete::Artboard {
                                                        design_id: design_id_del.clone(),
                                                        artboard_id: ab_id_del.clone(),
                                                        title: ab_title_del.clone(),
                                                    });
                                                cx.notify();
                                            }))
                                            .child(
                                                bicons::icon(glyph::X)
                                                    .size(px(10.0))
                                                    .text_color(bt.text_faint),
                                            ),
                                    ),
                            )
                            .when(is_confirming, |el| {
                                el.child(self.render_delete_confirm_row(
                                    format!("rail-page-cfm-{pane_key}-{}-{}", doc.id, ab.id),
                                    "Delete artboard?",
                                    bt,
                                    cx,
                                ))
                            })
                            .into_any_element()
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Real DOM Layers tree from `extract_artboard_layers(&html)`
        let layers = self.active_layers();
        let active_frame_title = self
            .selected_mockup()
            .map(|m| m.name.clone())
            .or_else(|| self.selected_artboard().map(|a| a.title.clone()))
            .unwrap_or_else(|| "Frame".to_string());

        let layer_rows: Vec<AnyElement> = if self.layers_frame_expanded {
            layers
                .iter()
                .map(|node| {
                    let is_sel = self.selected_layer_id.as_deref() == Some(node.id.as_str());
                    let node_id = node.id.clone();
                    let kind_color = if is_sel {
                        accent
                    } else {
                        layer_kind_color(node.kind, bt)
                    };
                    let guide_count = node.depth + 1;

                    div()
                        .id(SharedString::from(format!(
                            "fc-layer-{pane_key}-{}",
                            node.id
                        )))
                        .flex_none()
                        .w_full()
                        .h(px(25.0))
                        .pr(px(8.0))
                        .pl(px(6.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .cursor_pointer()
                        .when(is_sel, |el| el.bg(accent.opacity(0.16)))
                        .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_layer(node_id.clone(), true, cx);
                        }))
                        // Indentation guides
                        .children((0..guide_count).map(|_| {
                            div()
                                .w(px(10.0))
                                .h_full()
                                .flex_none()
                                .pl(px(4.0))
                                .child(
                                    div()
                                        .w(px(1.0))
                                        .h_full()
                                        .bg(bt.border_faint.opacity(0.7)),
                                )
                        }))
                        .child(
                            bicons::icon(layer_kind_icon(node.kind))
                                .size(px(11.5))
                                .text_color(kind_color),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(11.0))
                                .font_weight(if is_sel {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_sel { bt.text } else { bt.text_muted })
                                .truncate()
                                .child(node.name.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(font_mono.clone())
                                .text_size(px(9.5))
                                .text_color(if is_sel { accent } else { bt.text_faint })
                                .child(node.tag.clone()),
                        )
                        .into_any_element()
                })
                .collect()
        } else {
            Vec::new()
        };

        let pages_count = artboard_rows.len();
        let layers_count = layers.len();

        let rail_content = div()
            .id(("ds-rail-layers-body", pane_key))
            .w_full()
            .px(px(6.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Pages / Artboards section
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex_none()
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id(("ds-sec-pages", pane_key))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .py(px(2.0))
                                    .px(px(4.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pages_section_open = !this.pages_section_open;
                                        cx.notify();
                                    }))
                                    .child(
                                        bicons::icon(if self.pages_section_open {
                                            glyph::ChevronDown
                                        } else {
                                            glyph::ChevronRight
                                        })
                                        .size(px(10.5))
                                        .text_color(bt.text_faint),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text_faint)
                                            .child(popover::tracked_upper("Pages")),
                                    )
                                    .child(
                                        div()
                                            .font_family(font_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(bt.text_faint)
                                            .child(pages_count.to_string()),
                                    ),
                            )
                            .child(popover::trigger_press_matching(
                                bt.ghost(("rail-add-ab", pane_key))
                                    .size(px(20.0))
                                    .rounded(px(5.0))
                                    .justify_center()
                                    .flex_none()
                                    .tooltip(|window, cx| {
                                        Tooltip::text("Add Artboard Frame (F)", window, cx)
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_create_prompt(
                                            CreatePromptKind::Artboard,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        bicons::icon(glyph::Plus)
                                            .size(px(11.5))
                                            .text_color(bt.text_muted),
                                    ),
                                |v| &mut v.toolbar_popup,
                                |p| {
                                    matches!(
                                        p,
                                        ToolbarPopup::CreatePrompt(CreatePromptKind::Artboard)
                                    )
                                },
                                cx,
                            )),
                    )
                    .when(self.pages_section_open, |el| {
                        el.when(artboard_rows.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .text_size(px(11.0))
                                    .text_color(bt.text_faint)
                                    .child("No artboards yet."),
                            )
                        })
                        .when(!artboard_rows.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .children(artboard_rows),
                            )
                        })
                    }),
            )
            // Hairline separator
            .child(
                div()
                    .flex_none()
                    .mx(px(4.0))
                    .h(px(1.0))
                    .bg(bt.border_faint),
            )
            // Interactive Layers Tree section
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex_none()
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id(("ds-sec-layers", pane_key))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .py(px(2.0))
                                    .px(px(4.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.layers_section_open = !this.layers_section_open;
                                        cx.notify();
                                    }))
                                    .child(
                                        bicons::icon(if self.layers_section_open {
                                            glyph::ChevronDown
                                        } else {
                                            glyph::ChevronRight
                                        })
                                        .size(px(10.5))
                                        .text_color(bt.text_faint),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text_faint)
                                            .child(popover::tracked_upper("Layers")),
                                    )
                                    .child(
                                        div()
                                            .font_family(font_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(bt.text_faint)
                                            .child(layers_count.to_string()),
                                    ),
                            ),
                    )
                    .when(self.layers_section_open, |el| {
                        let root_selected = self.selected_layer_id.is_none();
                        el.child(
                            div()
                                .id(("fc-layer-root", pane_key))
                                .flex_none()
                                .w_full()
                                .h(px(26.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .when(root_selected, |el| el.bg(bt.element_active.opacity(0.6)))
                                .when(!root_selected, |el| el.hover(move |s| s.bg(hover_bg)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.layers_frame_expanded = !this.layers_frame_expanded;
                                    this.selected_layer_id = None;
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(if self.layers_frame_expanded {
                                        glyph::ChevronDown
                                    } else {
                                        glyph::ChevronRight
                                    })
                                    .size(px(10.0))
                                    .text_color(bt.text_faint),
                                )
                                .child(
                                    bicons::icon(glyph::Frame)
                                        .size(px(11.5))
                                        .text_color(accent),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(bt.text)
                                        .truncate()
                                        .child(active_frame_title),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(font_mono)
                                        .text_size(px(9.5))
                                        .text_color(bt.text_faint)
                                        .child("frame"),
                                ),
                        )
                        .when(layer_rows.is_empty() && self.layers_frame_expanded, |el| {
                            el.child(
                                div()
                                    .flex_none()
                                    .px(px(22.0))
                                    .py(px(6.0))
                                    .text_size(px(10.5))
                                    .text_color(bt.text_faint)
                                    .child("No structural layers parsed yet."),
                            )
                        })
                        .children(layer_rows)
                    }),
            );

        scroll::Viewport::new(format!("ds-rail-vp-{pane_key}"), rail_content, Axis::Vertical)
            .fill()
            .into_any_element()
    }

    fn render_files_rail(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let accent = figcraft_accent(bt);
        let selected_path = match &self.active_item {
            ActiveItem::Mockup(p) => Some(p.as_path()),
            ActiveItem::Artboard => None,
        };

        let file_rows: Vec<AnyElement> = self
            .mockup_files
            .iter()
            .enumerate()
            .map(|(idx, file)| {
                let is_sel = selected_path == Some(file.abs_path.as_path());
                let file_clone = file.clone();
                let file_icon = match file.kind {
                    MockupFileKind::Svg => glyph::Diamond,
                    MockupFileKind::FigCraft => glyph::Palette,
                    MockupFileKind::Html => glyph::CodeXml,
                };

                div()
                    .id(SharedString::from(format!("rail-mockup-{pane_key}-{idx}")))
                    .flex_none()
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .when(is_sel, |el| el.bg(accent.opacity(0.14)))
                    .when(!is_sel, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_mockup(&file_clone, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        bicons::icon(file_icon)
                                            .size(px(12.0))
                                            .text_color(if is_sel { accent } else { bt.text_muted }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(11.5))
                                            .font_weight(if is_sel {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(bt.text)
                                            .truncate()
                                            .child(file.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(file.kind.label()),
                            ),
                    )
                    .child(
                        div()
                            .pl(px(18.0))
                            .text_size(px(9.5))
                            .font_family(font_mono.clone())
                            .text_color(bt.text_faint)
                            .truncate()
                            .child(file.rel_path.clone()),
                    )
                    .into_any_element()
            })
            .collect();

        let content = div()
            .id(("ds-rail-mockups-body", pane_key))
            .w_full()
            .px(px(6.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex_none()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(bt.text_faint)
                    .child(popover::tracked_upper("Workspace Files")),
            )
            .when(file_rows.is_empty(), |el| {
                el.child(
                    div().flex_none().child(bt.empty_state(
                        glyph::Palette,
                        "No mockup files",
                        "Add .figcraft, .svg, or .html files under docs/mockups/ or designs/.",
                    )),
                )
            })
            .children(file_rows);

        scroll::Viewport::new(format!("ds-mockups-vp-{pane_key}"), content, Axis::Vertical)
            .fill()
            .into_any_element()
    }

    fn render_delete_confirm_row(
        &self,
        id_prefix: String,
        prompt: &'static str,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_none()
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(bt.danger.opacity(0.10))
            .border_1()
            .border_color(bt.danger.opacity(0.32))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(bt.danger_muted)
                    .child(prompt),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        bt.button("Delete", ButtonStyle::Destructive, None)
                            .id(SharedString::from(format!("{id_prefix}-yes")))
                            .h(px(22.0))
                            .px(px(8.0))
                            .text_size(px(10.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_pending_delete(cx);
                            })),
                    )
                    .child(
                        bt.button("Cancel", ButtonStyle::Ghost, None)
                            .id(SharedString::from(format!("{id_prefix}-no")))
                            .h(px(22.0))
                            .px(px(8.0))
                            .text_size(px(10.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pending_delete = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // 3. Center Infinite Dot-Grid Canvas Stage + Floating Bottom Tool Dock
    // -------------------------------------------------------------------------

    fn render_live_webview_canvas(
        &self,
        signature: u64,
        layer_id: Option<&str>,
        build_html: impl FnOnce() -> String,
        allow_webview_paint: bool,
        is_dark: bool,
    ) -> AnyElement {
        let webview_ref = Rc::clone(&self.studio_webview);
        let loaded_canvas = Rc::clone(&self.loaded_canvas);
        let displayed_layer = Rc::clone(&self.displayed_layer);
        let canvas_input = self.canvas_input.clone();
        let document = CanvasDocument {
            signature,
            revision: self.webview_reload_nonce,
            mode: self.render_mode,
        };
        let studio_html =
            (allow_webview_paint && self.host_visible.get() && loaded_canvas.get() != Some(document))
                .then(build_html);
        let layer_id = layer_id.map(str::to_owned);
        let host_vis_ref = Rc::clone(&self.host_visible);
        let (canvas_bg, _) = figcraft_canvas_colors(is_dark);

        div()
            .flex_1()
            .w_full()
            .min_h_0()
            .bg(canvas_bg)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let mut slot = webview_ref.borrow_mut();
                        if !allow_webview_paint
                            || !host_vis_ref.get()
                            || f32::from(bounds.size.width) < 4.0
                            || f32::from(bounds.size.height) < 4.0
                        {
                            if let Some(wv) = slot.as_mut() {
                                wv.set_visible(false);
                            }
                            return;
                        }
                        if slot.is_none()
                            && let Some(mut wv) = NativeWebView::attach(window)
                        {
                            wv.set_draws_background(false);
                            wv.set_studio_message_handler(Box::new(move |message| {
                                let _ = canvas_input.try_send(message);
                            }));
                            *slot = Some(wv);
                        }
                        if let Some(wv) = slot.as_mut() {
                            wv.set_frame(bounds, window);
                            let mut displayed_layer = displayed_layer.borrow_mut();
                            if let Some(html) = studio_html {
                                if !wv.load_html_string(&html, None) {
                                    wv.set_visible(false);
                                    return;
                                }
                                loaded_canvas.set(Some(document));
                                *displayed_layer = layer_id;
                            } else if loaded_canvas.get() == Some(document) && *displayed_layer != layer_id {
                                wv.eval_js(&set_layer_script(signature, layer_id.as_deref()));
                                *displayed_layer = layer_id;
                            }
                            wv.set_visible(true);
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_html_canvas(
        &self,
        kind: &str,
        raw_html: &str,
        title: &str,
        viewport: DesignViewport,
        layer_id: Option<&str>,
        allow_webview_paint: bool,
        is_dark: bool,
    ) -> AnyElement {
        let (width, height) = viewport.dimensions();
        let zoom = self.canvas_zoom;
        let signature = compute_studio_signature(
            kind, title, raw_html, width, height, is_dark,
            self.render_mode, self.webview_reload_nonce,
        );
        self.render_live_webview_canvas(
            signature,
            layer_id,
            || build_artboard_studio_html(
                raw_html, title, viewport, zoom, is_dark, signature,
                self.render_mode == RenderMode::LiveCanvas, layer_id,
            ),
            allow_webview_paint,
            is_dark,
        )
    }

    fn render_floating_tool_dock(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let is_dark = bt.appearance.is_dark();
        let (canvas_bg, _) = figcraft_canvas_colors(is_dark);
        let accent = figcraft_accent(bt);
        let hover_bg = bt.element_hover;
        let font_mono = ui_font_mono(bt);

        let dock_bg: Hsla = if is_dark {
            rgb(0x1b1c22).into()
        } else {
            rgb(0xffffff).into()
        };
        let dock_border: Hsla = if is_dark {
            gpui::white().opacity(0.08)
        } else {
            bt.border
        };

        let can_export = !self.exporting && (active_doc.is_some() || selected_mockup.is_some());
        let can_ask_emu = active_doc.is_some() || selected_mockup.is_some();

        let select_active = self.canvas_tool == CanvasTool::Select;
        let show_preview = native_preview_available(selected_mockup);
        let frame_active = self.canvas_tool == CanvasTool::Frame;

        // Strictly inside a dedicated `flex_none()` strip BELOW the canvas stage
        // so it NEVER overlaps macOS `WKWebView` bounds!
        div()
            .w_full()
            .flex_none()
            .py(px(9.0))
            .px(px(12.0))
            .bg(canvas_bg)
            .border_t_1()
            .border_color(if is_dark {
                gpui::white().opacity(0.05)
            } else {
                bt.border_faint
            })
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .h(px(36.0))
                    .px(px(6.0))
                    .rounded(px(14.0))
                    .bg(dock_bg)
                    .border_1()
                    .border_color(dock_border)
                    .shadow_md()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    // Select tool (V)
                    .child(
                        div()
                            .id(("dock-tool-select", pane_key))
                            .size(px(26.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(select_active, |el| el.bg(accent.opacity(0.18)))
                            .when(!select_active, |el| el.hover(move |s| s.bg(hover_bg)))
                            .tooltip(|window, cx| Tooltip::text("Select tool (V)", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.canvas_tool = CanvasTool::Select;
                                this.set_render_mode(RenderMode::LiveCanvas, cx);
                                cx.notify();
                            }))
                            .child(
                                bicons::icon(glyph::MousePointer2)
                                    .size(px(13.0))
                                    .text_color(if select_active { accent } else { bt.text_muted }),
                            ),
                    )
                    // New Artboard Frame (F)
                    .child(
                        div()
                            .id(("dock-tool-frame", pane_key))
                            .size(px(26.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(frame_active, |el| el.bg(accent.opacity(0.18)))
                            .when(!frame_active, |el| el.hover(move |s| s.bg(hover_bg)))
                            .tooltip(|window, cx| {
                                Tooltip::text("New Artboard Frame (F)", window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_frame_prompt(window, cx);
                            }))
                            .child(
                                bicons::icon(glyph::Frame)
                                    .size(px(13.0))
                                    .text_color(if frame_active { accent } else { bt.text_muted }),
                            ),
                    )
                    .child(div().mx(px(4.0)).w(px(1.0)).h(px(16.0)).bg(bt.border_faint))
                    // Canvas selects layers; Preview lets controls receive input.
                    .children(
                        [
                            (RenderMode::LiveCanvas, glyph::MousePointer2, "Canvas — select layers"),
                            (RenderMode::Preview, glyph::Eye, "Interactive preview (Esc to exit)"),
                            (RenderMode::Wireframe, glyph::Layers, "Wireframe Preview"),
                            (RenderMode::Gallery, glyph::LayoutGrid, "Artboard Gallery"),
                        ]
                        .into_iter()
                        .filter(|(mode, _, _)| *mode != RenderMode::Preview || show_preview)
                        .map(|(mode, icon, tip)| {
                            let active = self.render_mode == mode;
                            div()
                                .id(SharedString::from(format!(
                                    "dock-mode-{pane_key}-{}",
                                    mode.label()
                                )))
                                .size(px(26.0))
                                .rounded(px(8.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(active, |el| el.bg(bt.element_active))
                                .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                .tooltip(move |window, cx| Tooltip::text(tip, window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_render_mode(mode, cx);
                                }))
                                .child(
                                    bicons::icon(icon)
                                        .size(px(13.0))
                                        .text_color(if active { bt.text } else { bt.text_muted }),
                                )
                        }),
                    )
                    .child(div().mx(px(4.0)).w(px(1.0)).h(px(16.0)).bg(bt.border_faint))
                    // Zoom Out / Fit / Zoom In
                    .child(
                        div()
                            .id(("dock-zoom-out", pane_key))
                            .size(px(24.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| Tooltip::text("Zoom out (⌘-)", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_canvas_zoom(this.canvas_zoom.zoom_out());
                                cx.notify();
                            }))
                            .child(
                                bicons::icon(glyph::Minus)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .id(("dock-zoom-fit", pane_key))
                            .h(px(24.0))
                            .px(px(6.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| Tooltip::text("Zoom to Fit (⌘0)", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_canvas_zoom(CanvasZoom::Fit);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .font_family(font_mono)
                                    .text_size(px(10.5))
                                    .text_color(bt.text)
                                    .child(self.canvas_zoom.label()),
                            ),
                    )
                    .child(
                        div()
                            .id(("dock-zoom-in", pane_key))
                            .size(px(24.0))
                            .rounded(px(7.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .tooltip(|window, cx| Tooltip::text("Zoom in (⌘+)", window, cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_canvas_zoom(this.canvas_zoom.zoom_in());
                                cx.notify();
                            }))
                            .child(
                                bicons::icon(glyph::Plus)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            ),
                    )
                    .child(div().mx(px(4.0)).w(px(1.0)).h(px(16.0)).bg(bt.border_faint))
                    // Ask Emu to Edit (focuses AI Design Prompt in Right Inspector)
                    .child(
                        div()
                            .id(("dock-ask-emu", pane_key))
                            .h(px(26.0))
                            .px(px(9.0))
                            .rounded(px(9.0))
                            .bg(accent.opacity(0.16))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(!can_ask_emu, |el| el.opacity(0.4).cursor_default())
                            .when(can_ask_emu, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(accent.opacity(0.24)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus_ai_prompt(window, cx);
                                    }))
                            })
                            .tooltip(|window, cx| {
                                Tooltip::text("Ask Emu to edit or redesign this screen", window, cx)
                            })
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(12.0))
                                    .text_color(accent),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Ask Emu"),
                            ),
                    )
                    // Export SVG
                    .child(
                        div()
                            .id(("dock-export-svg", pane_key))
                            .size(px(26.0))
                            .rounded(px(8.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!can_export, |el| el.opacity(0.4).cursor_default())
                            .when(can_export, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_current_in_figcraft(cx);
                                    }))
                            })
                            .tooltip(|window, cx| {
                                Tooltip::text("Export SVG wireframe / Open in FigCraft", window, cx)
                            })
                            .child(
                                bicons::icon(glyph::Download)
                                    .size(px(13.0))
                                    .text_color(bt.text_muted),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_center_stage(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_dark = bt.appearance.is_dark();
        let (canvas_bg, _) = figcraft_canvas_colors(is_dark);
        let selected_ab = self.selected_artboard();
        let selected_cached = self.selected_cached();
        let overlay_active = self.has_active_overlay();
        let can_show_native_canvas =
            self.render_mode.uses_native_canvas() && is_native_webview_supported();

        let mut using_webview = false;
        let allow_webview_paint = !overlay_active;
        let layer_id = (self.render_mode == RenderMode::LiveCanvas && self.preview_matches_layers())
            .then_some(self.selected_layer_id.as_deref())
            .flatten();

        let canvas_content: AnyElement = if let Some(mockup) = selected_mockup {
            match mockup.kind {
                MockupFileKind::FigCraft => self.render_figcraft_binary_card(mockup, bt, cx),
                MockupFileKind::Svg => {
                    if let Some(cached) = self.mockup_asset_cache.get(&mockup.abs_path) {
                        if can_show_native_canvas {
                            using_webview = true;
                            let zoom = self.canvas_zoom;
                            let sig = compute_studio_signature(
                                "svg",
                                &mockup.rel_path,
                                &cached.content,
                                0,
                                0,
                                is_dark,
                                self.render_mode,
                                self.webview_reload_nonce,
                            );
                            self.render_live_webview_canvas(
                                sig,
                                None,
                                || build_svg_studio_html(
                                    &cached.content, &mockup.rel_path, zoom, is_dark, sig,
                                ),
                                allow_webview_paint,
                                is_dark,
                            )
                        } else {
                            self.render_svg_fallback_card(mockup, cached, bt, cx)
                        }
                    } else if self.loading_mockup.as_ref() == Some(&mockup.abs_path) {
                        div()
                            .flex_1()
                            .relative()
                            .child(render_dot_grid_background(is_dark))
                            .child(
                                div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(bt.empty_state(
                                        glyph::Palette,
                                        "Loading SVG canvas…",
                                        mockup.rel_path.clone(),
                                    )),
                            )
                            .into_any_element()
                    } else {
                        self.render_figcraft_binary_card(mockup, bt, cx)
                    }
                }
                MockupFileKind::Html => {
                    if let Some(cached) = self.mockup_asset_cache.get(&mockup.abs_path) {
                        let vp = active_doc
                            .map(|d| d.viewport)
                            .unwrap_or(DesignViewport::Desktop);
                        if can_show_native_canvas {
                            using_webview = true;
                            self.render_html_canvas(
                                "html-mockup", &cached.content, &mockup.name, vp,
                                layer_id, allow_webview_paint, is_dark,
                            )
                        } else {
                            let mock_doc = DesignDoc {
                                id: "mockup".to_string(),
                                title: mockup.name.clone(),
                                viewport: vp,
                                artboards: Vec::new(),
                            };
                            let mock_ab = Artboard {
                                id: "mockup".to_string(),
                                title: mockup.name.clone(),
                                cell: Default::default(),
                                notes: String::new(),
                            };
                            self.render_single_viewport_preview(
                                &mock_doc,
                                &mock_ab,
                                &cached.summary,
                                &cached.layers,
                                bt,
                                cx,
                            )
                        }
                    } else {
                        div()
                            .flex_1()
                            .relative()
                            .child(render_dot_grid_background(is_dark))
                            .child(
                                div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(bt.empty_state(
                                        glyph::CodeXml,
                                        "Loading HTML mockup…",
                                        mockup.rel_path.clone(),
                                    )),
                            )
                            .into_any_element()
                    }
                }
            }
        } else if self.loading && self.designs.is_empty() {
            div()
                .flex_1()
                .relative()
                .child(render_dot_grid_background(is_dark))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(bt.empty_state(
                            glyph::LayoutGrid,
                            "Loading Design Studio…",
                            "Reading artboards and workspace design assets.",
                        )),
                )
                .into_any_element()
        } else if let Some(doc) = active_doc {
            if doc.artboards.is_empty() {
                div()
                    .flex_1()
                    .relative()
                    .child(render_dot_grid_background(is_dark))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(bt.empty_state(
                                glyph::Frame,
                                "No artboards in this design",
                                "Press F or click the Frame tool below to add your first screen.",
                            )),
                    )
                    .into_any_element()
            } else {
                match self.render_mode {
                    RenderMode::LiveCanvas | RenderMode::Preview => {
                        let ab = selected_ab.or_else(|| doc.artboards.first());
                        if let Some(ab) = ab {
                            if is_native_webview_supported() {
                                using_webview = true;
                                let key = (doc.id.clone(), ab.id.clone());
                                let raw_html = self.artboard_cache.get(&key)
                                    .map(|entry| entry.preview_html.as_str())
                                    .unwrap_or("");
                                self.render_html_canvas(
                                    "artboard", raw_html, &ab.title, doc.viewport,
                                    layer_id, allow_webview_paint, is_dark,
                                )
                            } else {
                                let summary = selected_cached
                                    .map(|c| c.summary.clone())
                                    .unwrap_or_default();
                                let layers = selected_cached
                                    .map(|c| c.layers.clone())
                                    .unwrap_or_default();
                                self.render_single_viewport_preview(
                                    doc, ab, &summary, &layers, bt, cx,
                                )
                            }
                        } else {
                            div().flex_1().into_any_element()
                        }
                    }
                    RenderMode::Wireframe => {
                        let ab = selected_ab.or_else(|| doc.artboards.first());
                        if let Some(ab) = ab {
                            let summary = selected_cached
                                .map(|c| c.summary.clone())
                                .unwrap_or_default();
                            let layers = selected_cached
                                .map(|c| c.layers.clone())
                                .unwrap_or_default();
                            self.render_single_viewport_preview(doc, ab, &summary, &layers, bt, cx)
                        } else {
                            div().flex_1().into_any_element()
                        }
                    }
                    RenderMode::Gallery => self.render_gallery_grid(doc, bt, cx),
                }
            }
        } else {
            div()
                .flex_1()
                .relative()
                .child(render_dot_grid_background(is_dark))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(bt.empty_state(
                            glyph::Frame,
                            "No designs yet",
                            "Open the Design switcher above to create your first canvas.",
                        )),
                )
                .into_any_element()
        };

        if !using_webview || !self.host_visible.get() || overlay_active {
            self.hide_studio_webview();
        }

        let tool_dock = self.render_floating_tool_dock(active_doc, selected_mockup, bt, cx);

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(canvas_bg)
            .child(canvas_content)
            .child(tool_dock)
            .into_any_element()
    }

    fn render_figcraft_binary_card(
        &self,
        mockup: &MockupFile,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let accent = figcraft_accent(bt);
        let is_dark = bt.appearance.is_dark();

        div()
            .flex_1()
            .relative()
            .child(render_dot_grid_background(is_dark))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(440.0))
                            .p(px(24.0))
                            .rounded(px(12.0))
                            .bg(bt.surface)
                            .border_1()
                            .border_color(bt.border_faint)
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .size(px(44.0))
                                    .rounded(px(10.0))
                                    .bg(accent.opacity(0.14))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        bicons::icon(glyph::Palette)
                                            .size(px(20.0))
                                            .text_color(accent),
                                    ),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Title)
                                    .text_color(bt.text)
                                    .child(mockup.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family(font_mono)
                                    .text_color(bt.text_faint)
                                    .child(mockup.rel_path.clone()),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Callout)
                                    .text_color(bt.text_muted)
                                    .child("Native FigCraft document. Launch directly in FigCraft.app to edit vector frames, symbols, and layers."),
                            )
                            .child(
                                bt.button("", ButtonStyle::Prominent, None)
                                    .id(("fc-launch-card", pane_key))
                                    .h(px(28.0))
                                    .px(px(12.0))
                                    .gap(px(6.0))
                                    .text_size(px(12.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_current_in_figcraft(cx);
                                    }))
                                    .child(
                                        bicons::icon(glyph::ExternalLink)
                                            .size(px(12.5))
                                            .text_color(bt.on_solid),
                                    )
                                    .child(if self.figcraft_installed {
                                        "Open in FigCraft.app"
                                    } else {
                                        "Open Mockup File"
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_svg_fallback_card(
        &self,
        mockup: &MockupFile,
        cached_svg: &CachedMockupAsset,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let is_dark = bt.appearance.is_dark();

        div()
            .flex_1()
            .relative()
            .child(render_dot_grid_background(is_dark))
            .child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(24.0))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(480.0))
                            .p(px(20.0))
                            .rounded(px(10.0))
                            .bg(bt.surface)
                            .border_1()
                            .border_color(bt.border_faint)
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_style(TextStyle::Title)
                                            .text_color(bt.text)
                                            .child(mockup.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(5.0))
                                            .bg(bt.surface_raised)
                                            .font_family(font_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(bt.text_muted)
                                            .child("SVG"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family(font_mono)
                                    .text_color(bt.text_faint)
                                    .child(format!(
                                        "{} · {}L · {} B",
                                        mockup.rel_path, cached_svg.line_count, cached_svg.byte_count
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        bt.button("Switch to Canvas", ButtonStyle::Secondary, None)
                                            .id(("svg-fallback-live", pane_key))
                                            .h(px(26.0))
                                            .px(px(10.0))
                                            .text_size(px(11.5))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.render_mode = RenderMode::LiveCanvas;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        bt.button("Open in FigCraft", ButtonStyle::Prominent, None)
                                            .id(("svg-fallback-fc", pane_key))
                                            .h(px(26.0))
                                            .px(px(10.0))
                                            .text_size(px(11.5))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.open_current_in_figcraft(cx);
                                            })),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_single_viewport_preview(
        &self,
        doc: &DesignDoc,
        ab: &Artboard,
        summary: &WireframeSummary,
        layers: &[DesignLayerNode],
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let is_dark = bt.appearance.is_dark();
        let accent = figcraft_accent(bt);
        let is_mobile = matches!(doc.viewport, DesignViewport::Phone);
        let (vw, vh) = doc.viewport.dimensions();

        let zoom_factor = self.canvas_zoom.fixed_scale().unwrap_or(1.0);
        let base_w: f32 = match doc.viewport {
            DesignViewport::Desktop => 780.0,
            DesignViewport::Laptop => 680.0,
            DesignViewport::Tablet => 520.0,
            DesignViewport::Phone => 360.0,
        };
        let base_min_h: f32 = match doc.viewport {
            DesignViewport::Desktop => 460.0,
            DesignViewport::Laptop => 430.0,
            DesignViewport::Tablet => 520.0,
            DesignViewport::Phone => 580.0,
        };
        let frame_w = px((base_w * zoom_factor).clamp(260.0, 1240.0));
        let frame_min_h = px((base_min_h * zoom_factor).clamp(320.0, 960.0));

        let selected_layer = self.selected_layer().cloned();
        let frame_selected = selected_layer.is_none();

        let find_layer_id = |tags: &[&str], text: &str| -> Option<String> {
            let needle = text.trim();
            layers
                .iter()
                .find(|l| {
                    tags.contains(&l.tag.as_str())
                        && (!needle.is_empty()
                            && (l.name.eq_ignore_ascii_case(needle)
                                || l.text_preview.eq_ignore_ascii_case(needle)))
                })
                .or_else(|| layers.iter().find(|l| tags.contains(&l.tag.as_str())))
                .map(|l| l.id.clone())
        };

        let nav_highlighted = selected_layer
            .as_ref()
            .is_some_and(|l| matches!(l.tag.as_str(), "nav" | "header" | "a"));
        let nav_layer_id = find_layer_id(&["nav", "header"], "");

        let nav_strip = (!summary.nav_links.is_empty()).then(|| {
            div()
                .id(("wf-nav", pane_key))
                .flex_none()
                .w_full()
                .px(px(18.0))
                .py(px(11.0))
                .border_b_1()
                .border_color(if nav_highlighted {
                    accent
                } else {
                    bt.border_faint
                })
                .bg(if nav_highlighted {
                    accent.opacity(0.08)
                } else {
                    bt.surface
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .cursor_pointer()
                .when_some(nav_layer_id, |el, lid| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.select_layer(lid.clone(), true, cx);
                    }))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(accent))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(bt.text)
                                .child(ab.title.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap(px(10.0))
                        .children(summary.nav_links.iter().take(5).map(|link| {
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(link.clone())
                        })),
                )
        });

        let has_content = !summary.headings.is_empty()
            || !summary.paragraphs.is_empty()
            || !summary.buttons.is_empty()
            || !summary.inputs.is_empty()
            || !summary.cards.is_empty();

        let h1_highlighted = selected_layer
            .as_ref()
            .is_some_and(|l| l.tag == "h1" || l.text_preview == summary.title);
        let h1_layer_id = find_layer_id(&["h1", "h2"], &summary.title);

        let body_surface = div()
            .flex_1()
            .w_full()
            .p(if is_mobile { px(16.0) } else { px(24.0) })
            .flex()
            .flex_col()
            .gap(px(14.0))
            .bg(if is_dark { rgb(0x16171c) } else { rgb(0xffffff) })
            .when(!has_content, |el| {
                el.child(bt.empty_state(
                    glyph::Code,
                    "Empty artboard frame",
                    "Open the Code inspector tab to author HTML/CSS or ask Emu to generate this screen.",
                ))
            })
            .when(has_content, |el| {
                el.child(
                    div()
                        .flex_none()
                        .w_full()
                        .p(if is_mobile { px(16.0) } else { px(22.0) })
                        .rounded(px(8.0))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(if h1_highlighted { accent } else { bt.border_faint })
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .when(!summary.badges.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .children(summary.badges.iter().take(4).map(|b| {
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded_full()
                                            .bg(bt.surface_raised)
                                            .text_size(px(10.5))
                                            .text_color(bt.text_muted)
                                            .child(b.clone())
                                    })),
                            )
                        })
                        .child(
                            div()
                                .id(("wf-h1", pane_key))
                                .rounded(px(4.0))
                                .px(px(4.0))
                                .py(px(2.0))
                                .when(h1_highlighted, |el| el.bg(accent.opacity(0.14)))
                                .cursor_pointer()
                                .when_some(h1_layer_id, |el, lid| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_layer(lid.clone(), true, cx);
                                    }))
                                })
                                .child(
                                    div()
                                        .text_size(if is_mobile { px(18.0) } else { px(22.0) })
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(bt.text)
                                        .child(summary.title.clone()),
                                ),
                        )
                        .children(summary.paragraphs.iter().take(2).map(|p| {
                            div()
                                .text_size(px(12.5))
                                .text_color(bt.text_muted)
                                .child(p.clone())
                        }))
                        .when(!summary.buttons.is_empty(), |el| {
                            el.child(
                                div()
                                    .pt(px(4.0))
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .children(summary.buttons.iter().take(5).enumerate().map(
                                        |(idx, label)| {
                                            let is_primary = idx == 0;
                                            let btn_hl = selected_layer.as_ref().is_some_and(|l| {
                                                l.kind == DesignLayerKind::Button
                                                    && (l.name.eq_ignore_ascii_case(label)
                                                        || l.text_preview
                                                            .eq_ignore_ascii_case(label))
                                            });
                                            let btn_lid = find_layer_id(&["button", "a"], label);
                                            div()
                                                .id(SharedString::from(format!(
                                                    "wf-btn-{pane_key}-{idx}"
                                                )))
                                                .px(px(14.0))
                                                .py(px(6.0))
                                                .rounded(px(6.0))
                                                .bg(if is_primary {
                                                    bt.solid
                                                } else {
                                                    bt.surface_raised
                                                })
                                                .border_1()
                                                .border_color(if btn_hl {
                                                    accent
                                                } else {
                                                    bt.border_faint
                                                })
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_primary {
                                                    bt.on_solid
                                                } else {
                                                    bt.text
                                                })
                                                .cursor_pointer()
                                                .when_some(btn_lid, |el, lid| {
                                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                                        this.select_layer(lid.clone(), true, cx);
                                                    }))
                                                })
                                                .child(label.clone())
                                        },
                                    )),
                            )
                        }),
                )
                .when(!summary.inputs.is_empty(), |el| {
                    el.child(
                        div()
                            .flex_none()
                            .w_full()
                            .p(px(14.0))
                            .rounded(px(8.0))
                            .bg(bt.surface_card)
                            .border_1()
                            .border_color(bt.border_faint)
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .children(summary.inputs.iter().take(4).enumerate().map(|(idx, inp)| {
                                let inp_hl = selected_layer.as_ref().is_some_and(|l| {
                                    l.kind == DesignLayerKind::Input
                                        && (l.name.eq_ignore_ascii_case(&inp.placeholder)
                                            || l.text_preview
                                                .eq_ignore_ascii_case(&inp.placeholder))
                                });
                                let inp_lid =
                                    find_layer_id(&["input", "textarea"], &inp.placeholder);
                                div()
                                    .id(SharedString::from(format!("wf-inp-{pane_key}-{idx}")))
                                    .w_full()
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(6.0))
                                    .bg(bt.input_bg)
                                    .border_1()
                                    .border_color(if inp_hl { accent } else { bt.border_faint })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .cursor_pointer()
                                    .when_some(inp_lid, |el, lid| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_layer(lid.clone(), true, cx);
                                        }))
                                    })
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(bt.text_muted)
                                            .truncate()
                                            .child(inp.placeholder.clone()),
                                    )
                                    .child(
                                        div()
                                            .font_family(font_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(bt.text_faint)
                                            .child(inp.input_type.clone()),
                                    )
                            })),
                    )
                })
                .when(!summary.cards.is_empty(), |el| {
                    let card_min_w = if is_mobile { px(240.0) } else { px(190.0) };
                    el.child(
                        div()
                            .flex_none()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .gap(px(10.0))
                            .children(summary.cards.iter().take(6).enumerate().map(|(idx, card)| {
                                let sec_hl = selected_layer.as_ref().is_some_and(|l| {
                                    l.tag == card.tag
                                        || card
                                            .heading
                                            .as_deref()
                                            .is_some_and(|h| l.name.eq_ignore_ascii_case(h))
                                });
                                let sec_lid = find_layer_id(
                                    &[card.tag.as_str(), "section", "article", "div"],
                                    card.heading.as_deref().unwrap_or(""),
                                );
                                div()
                                    .id(SharedString::from(format!("wf-card-{pane_key}-{idx}")))
                                    .flex_1()
                                    .min_w(card_min_w)
                                    .p(px(12.0))
                                    .rounded(px(8.0))
                                    .bg(bt.surface_card)
                                    .border_1()
                                    .border_color(if sec_hl { accent } else { bt.border_faint })
                                    .flex()
                                    .flex_col()
                                    .gap(px(5.0))
                                    .cursor_pointer()
                                    .when_some(sec_lid, |el, lid| {
                                        el.on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_layer(lid.clone(), true, cx);
                                        }))
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .font_family(font_mono.clone())
                                                    .text_size(px(9.5))
                                                    .text_color(if sec_hl {
                                                        accent
                                                    } else {
                                                        bt.text_faint
                                                    })
                                                    .child(format!("<{}>", card.tag)),
                                            )
                                            .when(card.item_count > 0, |el| {
                                                el.child(
                                                    div()
                                                        .text_size(px(9.5))
                                                        .text_color(bt.text_faint)
                                                        .child(format!("{} items", card.item_count)),
                                                )
                                            }),
                                    )
                                    .when_some(card.heading.clone(), |el, h| {
                                        el.child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.text)
                                                .child(h),
                                        )
                                    })
                                    .when_some(card.body.clone(), |el, body| {
                                        el.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(bt.text_muted)
                                                .child(body),
                                        )
                                    })
                            })),
                    )
                })
            });

        // Figma-style Artboard Frame Header (muted mono label + dimensions above the crisp 4px frame)
        let frame_label = div()
            .flex_none()
            .w(frame_w)
            .pb(px(6.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .font_family(font_mono.clone())
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if frame_selected { accent } else { bt.text_muted })
                            .child(ab.title.clone()),
                    )
                    .when_some(selected_layer.as_ref(), |el, l| {
                        el.child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(accent.opacity(0.16))
                                .font_family(font_mono.clone())
                                .text_size(px(9.5))
                                .text_color(accent)
                                .child(format!("<{}> {}", l.tag, l.name)),
                        )
                    }),
            )
            .child(
                div()
                    .font_family(font_mono)
                    .text_size(px(10.5))
                    .text_color(if frame_selected {
                        accent.opacity(0.85)
                    } else {
                        bt.text_faint
                    })
                    .child(format!("{vw} × {vh}")),
            );

        let stage_content = div()
            .id(("ds-stage-body", pane_key))
            .w_full()
            .p(px(28.0))
            .flex()
            .flex_col()
            .items_center()
            .child(frame_label)
            .child(
                div()
                    .flex_none()
                    .w(frame_w)
                    .min_h(frame_min_h)
                    .rounded(px(4.0))
                    .bg(if is_dark { rgb(0x16171c) } else { rgb(0xffffff) })
                    .border_1()
                    .border_color(if frame_selected {
                        accent.opacity(0.65)
                    } else if is_dark {
                        gpui::white().opacity(0.09)
                    } else {
                        bt.border_strong
                    })
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .children(nav_strip)
                    .child(body_surface),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .child(render_dot_grid_background(is_dark))
            .child(
                scroll::Viewport::new(
                    format!("ds-stage-vp-{pane_key}"),
                    stage_content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    fn render_gallery_grid(
        &self,
        doc: &DesignDoc,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let is_dark = bt.appearance.is_dark();
        let accent = figcraft_accent(bt);
        let (vw, vh) = doc.viewport.dimensions();
        let dim_str = format!("{vw} × {vh}");
        let card_w = match doc.viewport {
            DesignViewport::Desktop => px(320.0),
            DesignViewport::Laptop => px(300.0),
            DesignViewport::Tablet => px(260.0),
            DesignViewport::Phone => px(220.0),
        };
        let preview_h = match doc.viewport {
            DesignViewport::Desktop => px(196.0),
            DesignViewport::Laptop => px(188.0),
            DesignViewport::Tablet => px(240.0),
            DesignViewport::Phone => px(280.0),
        };
        let hover_border = accent.opacity(0.55);

        let gallery_content = div()
            .id(("ds-gallery-body", pane_key))
            .w_full()
            .p(px(28.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(px(24.0))
                    .children(doc.artboards.iter().map(|ab| {
                        let is_selected =
                            self.selected_artboard_id.as_deref() == Some(ab.id.as_str());
                        let cached = self.artboard_cache.get(&(doc.id.clone(), ab.id.clone()));
                        let summary = cached.map(|c| &c.summary);
                        let layer_count = cached.map(|c| c.layers.len()).unwrap_or(0);
                        let is_dirty = cached.is_some_and(CachedArtboard::is_dirty);
                        let ab_id = ab.id.clone();
                        let ab_id_open = ab.id.clone();

                        div()
                            .flex_none()
                            .w(card_w)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            // Above-frame Figma label
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .font_family(font_mono.clone())
                                                    .text_size(px(11.0))
                                                    .font_weight(if is_selected {
                                                        FontWeight::SEMIBOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(if is_selected {
                                                        accent
                                                    } else {
                                                        bt.text_muted
                                                    })
                                                    .truncate()
                                                    .child(ab.title.clone()),
                                            )
                                            .when(is_dirty, |el| el.child(status_dot(bt.warning))),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(font_mono.clone())
                                            .text_size(px(10.0))
                                            .text_color(if is_selected {
                                                accent.opacity(0.85)
                                            } else {
                                                bt.text_faint
                                            })
                                            .child(dim_str.clone()),
                                    ),
                            )
                            // Crisp 4px artboard frame preview
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "gallery-card-{pane_key}-{}",
                                        ab.id
                                    )))
                                    .w_full()
                                    .h(preview_h)
                                    .rounded(px(4.0))
                                    .bg(if is_dark {
                                        rgb(0x18191f)
                                    } else {
                                        rgb(0xffffff)
                                    })
                                    .border_1()
                                    .border_color(if is_selected {
                                        accent
                                    } else if is_dark {
                                        gpui::white().opacity(0.08)
                                    } else {
                                        bt.border
                                    })
                                    .shadow_md()
                                    .when(!is_selected, |el| {
                                        el.hover(move |s| s.border_color(hover_border))
                                    })
                                    .p(px(14.0))
                                    .flex()
                                    .flex_col()
                                    .justify_between()
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                        let is_double = match event {
                                            ClickEvent::Mouse(m) => {
                                                m.down.click_count >= 2 || m.up.click_count >= 2
                                            }
                                            _ => false,
                                        };
                                        this.select_artboard(ab_id.clone(), cx);
                                        if is_double {
                                            this.render_mode = RenderMode::LiveCanvas;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(4.0))
                                                            .children(
                                                                summary
                                                                    .map(|s| s.palette.as_slice())
                                                                    .unwrap_or(&[])
                                                                    .iter()
                                                                    .take(5)
                                                                    .map(|sw| {
                                                                        div()
                                                                            .size(px(8.0))
                                                                            .rounded_full()
                                                                            .bg(rgb(sw.rgb))
                                                                            .border_1()
                                                                            .border_color(
                                                                                bt.border_faint,
                                                                            )
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        bt.ghost(SharedString::from(format!(
                                                            "gallery-open-{pane_key}-{}",
                                                            ab.id
                                                        )))
                                                        .h(px(20.0))
                                                        .px(px(6.0))
                                                        .rounded(px(4.0))
                                                        .text_size(px(10.0))
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.select_artboard(
                                                                    ab_id_open.clone(),
                                                                    cx,
                                                                );
                                                                this.render_mode =
                                                                    RenderMode::LiveCanvas;
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child("Open"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(13.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(
                                                        summary
                                                            .map(|s| s.title.clone())
                                                            .unwrap_or_else(|| ab.title.clone()),
                                                    ),
                                            )
                                            .when_some(
                                                summary.and_then(|s| s.paragraphs.first().cloned()),
                                                |el, p| {
                                                    el.child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(bt.text_muted)
                                                            .child(p),
                                                    )
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap(px(4.0))
                                                    .children(
                                                        summary
                                                            .map(|s| s.buttons.as_slice())
                                                            .unwrap_or(&[])
                                                            .iter()
                                                            .take(2)
                                                            .map(|btn| {
                                                                div()
                                                                    .px(px(6.0))
                                                                    .py(px(1.5))
                                                                    .rounded(px(4.0))
                                                                    .bg(bt.surface_raised)
                                                                    .text_size(px(9.5))
                                                                    .text_color(bt.text_muted)
                                                                    .child(btn.clone())
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .font_family(font_mono.clone())
                                                    .text_size(px(9.5))
                                                    .text_color(bt.text_faint)
                                                    .child(format!("{layer_count} layers")),
                                            ),
                                    ),
                            )
                    })),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .child(render_dot_grid_background(is_dark))
            .child(
                scroll::Viewport::new(
                    format!("ds-gallery-vp-{pane_key}"),
                    gallery_content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }

    // -------------------------------------------------------------------------
    // 4. Right FigCraft Contextual Inspector (280px, resizable 230..=420px)
    // -------------------------------------------------------------------------

    fn render_right_inspector(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.is_inspector_open() {
            return None;
        }
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let accent = figcraft_accent(bt);
        let dirty = self.is_selected_dirty();

        let header = div()
            .h(px(34.0))
            .px(px(10.0))
            .flex_none()
            .border_b_1()
            .border_color(bt.border_faint)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .children(
                        [
                            (InspectorTab::Design, "Design"),
                            (InspectorTab::Inspect, "Inspect"),
                            (InspectorTab::Code, if dirty { "Code •" } else { "Code" }),
                        ]
                        .into_iter()
                        .map(|(tab, label)| {
                            let active = self.inspector_tab == tab;
                            div()
                                .id(SharedString::from(format!(
                                    "ds-insp-tab-{pane_key}-{label}"
                                )))
                                .h_full()
                                .flex()
                                .items_center()
                                .relative()
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active { bt.text } else { bt.text_muted })
                                .when(!active, |el| el.hover(move |s| s.text_color(bt.text)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.inspector_tab = tab;
                                    cx.notify();
                                }))
                                .child(label)
                                .when(active, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .bottom_0()
                                            .h(px(2.0))
                                            .rounded_full()
                                            .bg(accent),
                                    )
                                })
                        }),
                    ),
            )
            .child(
                bt.ghost(("insp-close", pane_key))
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::text("Close Inspector", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_inspector(window, cx);
                    }))
                    .child(bicons::icon(glyph::X).size(px(11.5)).text_color(bt.text_muted)),
            );

        let body: AnyElement = match self.inspector_tab {
            InspectorTab::Design => {
                self.render_design_inspector_tab(active_doc, selected_mockup, bt, cx)
            }
            InspectorTab::Inspect => {
                self.render_inspect_layer_tab(active_doc, selected_mockup, bt, cx)
            }
            InspectorTab::Code => self.render_code_inspector_tab(selected_mockup, bt, cx),
        };

        Some(
            div()
                .w(px(self.right_inspector_width))
                .h_full()
                .flex_none()
                .bg(bt.surface)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_design_inspector_tab(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let hover_bg = bt.element_hover;
        let accent = figcraft_accent(bt);
        let active_viewport = active_doc
            .map(|d| d.viewport)
            .unwrap_or(DesignViewport::Desktop);
        let (vw, vh) = active_viewport.dimensions();

        let (palette, metrics, line_info, is_artboard) = if let Some(mockup) = selected_mockup {
            let cached = self.mockup_asset_cache.get(&mockup.abs_path);
            let palette = cached.map(|s| s.palette.clone()).unwrap_or_default();
            let metrics = [
                ("Format", mockup.kind.label().to_string()),
                ("Layers", cached.map(|c| c.layers.len().to_string()).unwrap_or_else(|| "0".to_string())),
                ("Colors", palette.len().to_string()),
                (
                    "Lines",
                    cached
                        .map(|s| s.line_count.to_string())
                        .unwrap_or_else(|| "—".to_string()),
                ),
            ];
            let line_info = cached
                .map(|c| format!("{} lines · {} bytes", c.line_count, c.byte_count))
                .unwrap_or_else(|| mockup.rel_path.clone());
            (palette, metrics, line_info, false)
        } else {
            let summary = self
                .selected_cached()
                .map(|c| c.summary.clone())
                .unwrap_or_default();
            let metrics = [
                ("Headings", summary.headings.len().to_string()),
                ("Buttons", summary.buttons.len().to_string()),
                ("Inputs", summary.inputs.len().to_string()),
                ("Sections", summary.cards.len().to_string()),
            ];
            let line_info = format!("{} lines · {} bytes", summary.line_count, summary.byte_count);
            (summary.palette, metrics, line_info, true)
        };

        let can_ask_emu = active_doc.is_some() || selected_mockup.is_some();
        let can_export = !self.exporting && (active_doc.is_some() || selected_mockup.is_some());
        let active_ab_for_delete = is_artboard
            .then(|| active_doc.zip(self.selected_artboard()))
            .flatten()
            .map(|(doc, ab)| (doc.id.clone(), ab.id.clone(), ab.title.clone()));
        let is_confirming_ab_del = matches!(
            (&self.pending_delete, &active_ab_for_delete),
            (
                Some(PendingDelete::Artboard { design_id, artboard_id, .. }),
                Some((d_id, a_id, _))
            ) if design_id == d_id && artboard_id == a_id
        );

        let device_presets = [
            (DesignViewport::Desktop, "Desktop", "1440"),
            (DesignViewport::Laptop, "Laptop", "1280"),
            (DesignViewport::Tablet, "Tablet", "768"),
            (DesignViewport::Phone, "Mobile", "390"),
        ];

        let preset_grid = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .children(device_presets.chunks(2).enumerate().map(|(row_idx, pair)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .children(pair.iter().enumerate().map(|(col_idx, &(vp, name, width_lbl))| {
                        let active = active_viewport == vp;
                        div()
                            .id(SharedString::from(format!(
                                "insp-vp-{pane_key}-{row_idx}-{col_idx}"
                            )))
                            .flex_1()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(if active {
                                accent.opacity(0.15)
                            } else {
                                bt.surface_card
                            })
                            .border_1()
                            .border_color(if active {
                                accent.opacity(0.5)
                            } else {
                                bt.border_faint
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_viewport_async(vp, cx);
                            }))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active { bt.text } else { bt.text_muted })
                                    .child(name),
                            )
                            .child(
                                div()
                                    .font_family(font_mono.clone())
                                    .text_size(px(10.0))
                                    .text_color(if active { accent } else { bt.text_faint })
                                    .child(width_lbl),
                            )
                    }))
            }));

        // Color Styles / Palette chips
        let swatch_chips: Vec<AnyElement> = palette
            .iter()
            .enumerate()
            .map(|(idx, sw)| {
                let hex = sw.hex.clone();
                let label = sw
                    .name
                    .as_deref()
                    .map(|n| format!("--{n}"))
                    .unwrap_or_else(|| sw.hex.clone());
                div()
                    .id(SharedString::from(format!("insp-swatch-{pane_key}-{idx}")))
                    .flex_none()
                    .w_full()
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Click to copy hex value", window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.copy_text_with_notice(
                            hex.clone(),
                            format!("Copied {hex} to clipboard"),
                            cx,
                        );
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                div()
                                    .size(px(13.0))
                                    .rounded(px(4.0))
                                    .flex_none()
                                    .bg(rgb(sw.rgb))
                                    .border_1()
                                    .border_color(bt.border_strong),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family(font_mono.clone())
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .flex_none()
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_family(font_mono.clone())
                                    .text_color(bt.text_faint)
                                    .child(sw.hex.clone()),
                            )
                            .child(
                                bicons::icon(glyph::Copy)
                                    .size(px(10.0))
                                    .text_color(bt.text_faint),
                            ),
                    )
                    .into_any_element()
            })
            .collect();

        // Collapsible Design System Token presets
        let selected_preset = if self.tokens_section_open {
            self.selected_cached().and_then(|cached| applied_design_preset(&cached.html))
        } else {
            None
        };
        let token_preset_rows: Vec<AnyElement> = DesignTokenPreset::ALL
            .iter()
            .map(|&preset| {
                let is_active = selected_preset == Some(preset);
                let preset_swatches = preset.preview_swatches();
                div()
                    .id(SharedString::from(format!(
                        "insp-preset-{pane_key}-{}",
                        preset.id()
                    )))
                    .flex_none()
                    .w_full()
                    .px(px(7.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .cursor_pointer()
                    .when(is_active, |el| el.bg(accent.opacity(0.14)))
                    .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_token_preset(preset, cx);
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(if is_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(preset.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .truncate()
                                    .child(preset.subtitle()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.5))
                            .flex_none()
                            .children(preset_swatches.into_iter().map(|c| {
                                div()
                                    .size(px(9.0))
                                    .rounded_full()
                                    .bg(rgb(c))
                                    .border_1()
                                    .border_color(bt.border_strong)
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        let insp_content = div()
            .id(("ds-insp-design-body", pane_key))
            .w_full()
            .px(px(12.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            // 1. Frame & Viewport
            .when(is_artboard, |el| {
                el.child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(section_label("Frame", bt))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(render_dim_box("W", &vw.to_string(), bt))
                                .child(render_dim_box("H", &vh.to_string(), bt)),
                        )
                        .child(preset_grid),
                )
                .child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
            })
            // 2. AI Design Prompt (Emu)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(11.0))
                                    .text_color(accent),
                            )
                            .child(section_label("AI Design Prompt", bt)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .min_h(px(34.0))
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .child(self.agent_prompt_input.clone()),
                    )
                    .child(
                        div()
                            .id(("insp-ask-emu-btn", pane_key))
                            .flex_none()
                            .w_full()
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .bg(accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .when(!can_ask_emu, |el| el.opacity(0.4).cursor_default())
                            .when(can_ask_emu, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.opacity(0.92))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ask_agent_to_iterate(cx);
                                    }))
                            })
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(12.0))
                                    .text_color(gpui::white()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(gpui::white())
                                    .child("Generate / Edit with Emu"),
                            ),
                    ),
            )
            .child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
            // 3. Color Styles / Palette Swatches
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(section_label("Color Styles", bt))
                            .child(
                                div()
                                    .font_family(font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(format!("{}", swatch_chips.len())),
                            ),
                    )
                    .when(swatch_chips.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(px(11.0))
                                .text_color(bt.text_faint)
                                .child("No hex colors detected."),
                        )
                    })
                    .when(!swatch_chips.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(swatch_chips),
                        )
                    }),
            )
            // 4. Collapsible Design System Token Presets
            .when(is_artboard && self.selected_cache_key().is_some(), |el| {
                el.child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id(("insp-toggle-tokens", pane_key))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tokens_section_open = !this.tokens_section_open;
                                        cx.notify();
                                    }))
                                    .child(section_label("Token Presets", bt))
                                    .child(
                                        bicons::icon(if self.tokens_section_open {
                                            glyph::ChevronDown
                                        } else {
                                            glyph::ChevronRight
                                        })
                                        .size(px(11.0))
                                        .text_color(bt.text_faint),
                                    ),
                            )
                            .when(self.tokens_section_open, |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(token_preset_rows),
                                )
                            }),
                    )
            })
            .child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
            // 5. Typography & Structure Summary (2x2 quiet metric grid)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(section_label("Structure", bt))
                            .child(
                                div()
                                    .font_family(font_mono.clone())
                                    .text_size(px(9.5))
                                    .text_color(bt.text_faint)
                                    .child(line_info),
                            ),
                    )
                    .children(metrics.chunks(2).map(|pair| {
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .children(pair.iter().map(|(label, val)| {
                                div()
                                    .flex_1()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(bt.surface_card)
                                    .border_1()
                                    .border_color(bt.border_faint)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(bt.text_faint)
                                            .child(*label),
                                    )
                                    .child(
                                        div()
                                            .font_family(font_mono.clone())
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(bt.text)
                                            .child(val.clone()),
                                    )
                            }))
                    })),
            )
            .child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
            // 6. Quick Actions
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Actions", bt))
                    .when(is_artboard && self.selected_artboard().is_some(), |el| {
                        el.child(
                            div()
                                .id(("insp-act-dup", pane_key))
                                .flex_none()
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.duplicate_selected_artboard_async(cx);
                                }))
                                .child(
                                    bicons::icon(glyph::CopyPlus)
                                        .size(px(12.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(bt.text)
                                        .child("Duplicate Artboard"),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id(("insp-act-svg", pane_key))
                            .flex_none()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .when(!can_export, |el| el.opacity(0.4).cursor_default())
                            .when(can_export, |el| {
                                el.cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_current_in_figcraft(cx);
                                    }))
                            })
                            .child(
                                bicons::icon(glyph::Download)
                                    .size(px(12.5))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(bt.text)
                                    .child(if selected_mockup.is_some() {
                                        "Open Mockup in Viewer"
                                    } else if self.figcraft_installed {
                                        "SVG Wireframe → FigCraft"
                                    } else {
                                        "Export SVG Wireframe"
                                    }),
                            ),
                    )
                    .when(active_doc.is_some(), |el| {
                        el.child(
                            div()
                                .id(("insp-act-gallery", pane_key))
                                .flex_none()
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .when(self.exporting, |el| el.opacity(0.4).cursor_default())
                                .when(!self.exporting, |el| {
                                    el.cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.export_and_open_gallery_async(cx);
                                        }))
                                })
                                .child(
                                    bicons::icon(glyph::ExternalLink)
                                        .size(px(12.5))
                                        .text_color(bt.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(bt.text)
                                        .child("Export Standalone HTML Gallery"),
                                ),
                        )
                    })
                    .when_some(active_ab_for_delete, |el, (d_id, a_id, title)| {
                        el.child(
                            div()
                                .id(("insp-act-del", pane_key))
                                .flex_none()
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(bt.danger.opacity(0.10)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pending_delete = Some(PendingDelete::Artboard {
                                        design_id: d_id.clone(),
                                        artboard_id: a_id.clone(),
                                        title: title.clone(),
                                    });
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(glyph::Trash)
                                        .size(px(12.5))
                                        .text_color(bt.danger_muted),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(bt.danger_muted)
                                        .child("Delete Artboard"),
                                ),
                        )
                    })
                    .when(is_confirming_ab_del, |el| {
                        el.child(self.render_delete_confirm_row(
                            format!("insp-del-cfm-{pane_key}"),
                            "Delete this artboard?",
                            bt,
                            cx,
                        ))
                    }),
            );

        scroll::Viewport::new(
            format!("ds-insp-design-vp-{pane_key}"),
            insp_content,
            Axis::Vertical,
        )
        .fill()
        .into_any_element()
    }

    fn render_inspect_layer_tab(
        &self,
        active_doc: Option<&DesignDoc>,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);
        let accent = figcraft_accent(bt);
        let hover_bg = bt.element_hover;

        let active_vp = active_doc
            .map(|d| d.viewport)
            .unwrap_or(DesignViewport::Desktop);
        let frame_dim = active_vp.dimension_label();
        let selected_layer = self.selected_layer().cloned();

        let content = if let Some(layer) = selected_layer {
            let selector = build_layer_css_selector(&layer);
            let css_snippet = format!(
                "{selector} {{\n  /* role: {} · depth: {} */\n}}\n\n{}",
                layer.kind.label(),
                layer.depth,
                layer.html_snippet
            );
            let snippet_for_copy = css_snippet.clone();
            let text_for_copy = layer.text_preview.clone();
            let layer_for_emu = format!(
                "Update the <{}> \"{}\" layer{}: ",
                layer.tag,
                layer.name,
                if layer.classes.is_empty() {
                    String::new()
                } else {
                    format!(" (.{})", layer.classes.join("."))
                }
            );

            div()
                .id(("ds-insp-layer-body", pane_key))
                .w_full()
                .px(px(12.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                // Selected layer header
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(
                                    div()
                                        .size(px(24.0))
                                        .rounded(px(6.0))
                                        .flex_none()
                                        .bg(accent.opacity(0.14))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            bicons::icon(layer_kind_icon(layer.kind))
                                                .size(px(12.5))
                                                .text_color(accent),
                                        ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(bt.text)
                                                .truncate()
                                                .child(layer.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .font_family(font_mono.clone())
                                                .text_size(px(10.0))
                                                .text_color(bt.text_faint)
                                                .child(format!("<{}> · {}", layer.tag, layer.kind.label())),
                                        ),
                                ),
                        )
                        .child(
                            bt.ghost(("insp-layer-clear", pane_key))
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(5.0))
                                .text_size(px(10.5))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.selected_layer_id = None;
                                    cx.notify();
                                }))
                                .child("Clear"),
                        ),
                )
                .child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
                // Computed properties 2x2 grid
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(section_label("Properties", bt))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(render_dim_box("Tag", &format!("<{}>", layer.tag), bt))
                                .child(render_dim_box("Role", layer.kind.label(), bt)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(render_dim_box("Depth", &format!("L{}", layer.depth), bt))
                                .child(render_dim_box("Frame", frame_dim, bt)),
                        ),
                )
                // Classes
                .when(!layer.classes.is_empty(), |el| {
                    el.child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(section_label("Classes", bt))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(5.0))
                                        .children(layer.classes.iter().enumerate().map(|(i, cls)| {
                                            let cls_copy = format!(".{cls}");
                                            div()
                                                .id(SharedString::from(format!(
                                                    "insp-cls-{pane_key}-{i}"
                                                )))
                                                .px(px(7.0))
                                                .py(px(2.5))
                                                .rounded(px(5.0))
                                                .bg(bt.surface_card)
                                                .border_1()
                                                .border_color(bt.border_faint)
                                                .font_family(font_mono.clone())
                                                .text_size(px(10.5))
                                                .text_color(bt.text)
                                                .cursor_pointer()
                                                .hover(move |s| s.bg(hover_bg))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text_with_notice(
                                                        cls_copy.clone(),
                                                        format!("Copied {cls_copy}"),
                                                        cx,
                                                    );
                                                }))
                                                .child(format!(".{cls}"))
                                        })),
                                ),
                        )
                })
                // Text preview
                .when(!layer.text_preview.is_empty(), |el| {
                    el.child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(section_label("Content", bt))
                                        .child(
                                            bt.ghost(("insp-copy-text", pane_key))
                                                .h(px(20.0))
                                                .px(px(6.0))
                                                .rounded(px(4.0))
                                                .gap(px(4.0))
                                                .text_size(px(10.0))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_text_with_notice(
                                                        text_for_copy.clone(),
                                                        "Copied layer text",
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    bicons::icon(glyph::Copy)
                                                        .size(px(10.0))
                                                        .text_color(bt.text_faint),
                                                )
                                                .child("Copy"),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(9.0))
                                        .py(px(7.0))
                                        .rounded(px(6.0))
                                        .bg(bt.surface_card)
                                        .border_1()
                                        .border_color(bt.border_faint)
                                        .text_size(px(11.5))
                                        .text_color(bt.text)
                                        .child(layer.text_preview.clone()),
                                ),
                        )
                })
                // CSS / HTML Snippet with 1-click Copy
                .child(div().flex_none().h(px(1.0)).bg(bt.border_faint))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(section_label("CSS / HTML Snippet", bt))
                                .child(
                                    bt.ghost(("insp-copy-snippet", pane_key))
                                        .h(px(20.0))
                                        .px(px(6.0))
                                        .rounded(px(4.0))
                                        .gap(px(4.0))
                                        .text_size(px(10.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_text_with_notice(
                                                snippet_for_copy.clone(),
                                                "Copied layer HTML/CSS snippet",
                                                cx,
                                            );
                                        }))
                                        .child(
                                            bicons::icon(glyph::Copy)
                                                .size(px(10.0))
                                                .text_color(bt.text_faint),
                                        )
                                        .child("Copy"),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .p(px(9.0))
                                .rounded(px(6.0))
                                .bg(bt.bg)
                                .border_1()
                                .border_color(bt.border_faint)
                                .font_family(font_mono)
                                .text_size(px(10.5))
                                .text_color(bt.text_muted)
                                .child(css_snippet),
                        ),
                )
                // Quick Emu layer edit action
                .when(selected_mockup.is_none(), |el| {
                    el.child(
                        div()
                            .id(("insp-layer-emu", pane_key))
                            .flex_none()
                            .w_full()
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .bg(accent.opacity(0.14))
                            .border_1()
                            .border_color(accent.opacity(0.35))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(accent.opacity(0.22)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.agent_prompt_input.update(cx, |inp, cx| {
                                    inp.set_value(layer_for_emu.clone(), cx);
                                });
                                this.focus_ai_prompt(window, cx);
                            }))
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(12.0))
                                    .text_color(accent),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(bt.text)
                                    .child("Ask Emu to Edit Layer"),
                            ),
                    )
                })
        } else {
            let quick_layers: Vec<DesignLayerNode> =
                self.active_layers().iter().take(8).cloned().collect();

            div()
                .id(("ds-insp-layer-empty", pane_key))
                .w_full()
                .px(px(12.0))
                .py(px(14.0))
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_none()
                        .p(px(12.0))
                        .rounded(px(8.0))
                        .bg(bt.surface_card)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    bicons::icon(glyph::Layers)
                                        .size(px(13.0))
                                        .text_color(accent),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(bt.text)
                                        .child("No layer selected"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child("Click any element in the Layers tree or Wireframe canvas to inspect its tag, classes, role, and copyable CSS/HTML snippet."),
                        ),
                )
                .when(!quick_layers.is_empty(), |el| {
                    el.child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(section_label("Detected Layers", bt))
                            .children(quick_layers.into_iter().map(|node| {
                                let lid = node.id.clone();
                                div()
                                    .id(SharedString::from(format!(
                                        "insp-quick-layer-{pane_key}-{}",
                                        node.id
                                    )))
                                    .flex_none()
                                    .h(px(26.0))
                                    .px(px(8.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_layer(lid.clone(), false, cx);
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(
                                                bicons::icon(layer_kind_icon(node.kind))
                                                    .size(px(11.5))
                                                    .text_color(layer_kind_color(node.kind, bt)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(bt.text)
                                                    .truncate()
                                                    .child(node.name),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(font_mono.clone())
                                            .text_size(px(9.5))
                                            .text_color(bt.text_faint)
                                            .child(node.tag),
                                    )
                            })),
                    )
                })
        };

        scroll::Viewport::new(
            format!("ds-insp-layer-vp-{pane_key}"),
            content,
            Axis::Vertical,
        )
        .fill()
        .into_any_element()
    }

    fn render_code_inspector_tab(
        &self,
        selected_mockup: Option<&MockupFile>,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_key = self.pane_id.0.as_u64_pair().0;
        let font_mono = ui_font_mono(bt);

        if let Some(mockup) = selected_mockup {
            let preview_code = self
                .mockup_asset_cache
                .get(&mockup.abs_path)
                .map(|c| c.content.chars().take(16_000).collect::<String>())
                .unwrap_or_else(|| match mockup.kind {
                    MockupFileKind::FigCraft => {
                        "<!-- Binary .figcraft document — export or open in FigCraft.app -->"
                            .to_string()
                    }
                    MockupFileKind::Svg => "<!-- Loading SVG source… -->".to_string(),
                    MockupFileKind::Html => "<!-- Loading HTML source… -->".to_string(),
                });
            let lang = match mockup.kind {
                MockupFileKind::Html => "html",
                MockupFileKind::Svg | MockupFileKind::FigCraft => "xml",
            };
            let code_body = div()
                .id(("insp-mockup-src-body", pane_key))
                .w_full()
                .p(px(10.0))
                .child(
                    CodeBlock::new(
                        SharedString::from(format!("mockup-code-{pane_key}")),
                        preview_code,
                    )
                    .language(lang),
                );

            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .h(px(32.0))
                        .px(px(10.0))
                        .flex_none()
                        .border_b_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_family(font_mono.clone())
                                .text_color(bt.text)
                                .truncate()
                                .child(mockup.name.clone()),
                        )
                        .child(
                            div()
                                .font_family(font_mono)
                                .text_size(px(10.0))
                                .text_color(bt.text_faint)
                                .child(mockup.kind.label()),
                        ),
                )
                .child(
                    scroll::Viewport::new(
                        format!("ds-mockup-src-vp-{pane_key}"),
                        code_body,
                        Axis::Vertical,
                    )
                    .fill(),
                )
                .into_any_element();
        }

        let dirty = self.is_selected_dirty();
        let has_selection = self.selected_cache_key().is_some();
        let can_save = has_selection && !self.is_saving();
        let (line, col) = self.source_editor.read(cx).cursor_line_col();
        let total_lines = self.source_editor.read(cx).line_count();
        let file_label = self
            .selected_artboard()
            .map(|a| format!("{}/index.html", a.id))
            .unwrap_or_else(|| "No artboard".to_string());

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(32.0))
                    .px(px(10.0))
                    .flex_none()
                    .border_b_1()
                    .border_color(bt.border_faint)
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
                                bicons::icon(glyph::Code)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_family(font_mono.clone())
                                    .text_color(bt.text)
                                    .truncate()
                                    .child(file_label),
                            )
                            .when(dirty, |el| el.child(status_dot(bt.warning))),
                    )
                    .when(self.manual_preview && has_selection, |el| {
                        let stale = !self.preview_matches_layers();
                        el.child(
                            bt.button("Refresh", ButtonStyle::Secondary, None)
                                .id(("ds-refresh-preview", pane_key))
                                .flex_none()
                                .h(px(22.0))
                                .px(px(8.0))
                                .text_size(px(11.0))
                                .tooltip(|window, cx| {
                                    Tooltip::text("Refresh preview without saving", window, cx)
                                })
                                .when(!stale, |el| el.opacity(0.4).cursor_default())
                                .when(stale, |el| {
                                    el.on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(key) = this.selected_cache_key() {
                                            this.refresh_preview(&key, cx);
                                        }
                                    }))
                                }),
                        )
                    })
                    .child(
                        bt.button(
                            if self.is_saving() { "Saving…" } else { "Save" },
                            if dirty {
                                ButtonStyle::Prominent
                            } else {
                                ButtonStyle::Secondary
                            },
                            None,
                        )
                        .id(("ds-save-src", pane_key))
                        .h(px(22.0))
                        .px(px(9.0))
                        .text_size(px(11.0))
                        .when(!can_save, |el| el.opacity(0.4).cursor_default())
                        .tooltip(|window, cx| {
                            Tooltip::text("Save artboard HTML to disk (⌘S)", window, cx)
                        })
                        .when(can_save, |el| {
                            el.on_click(cx.listener(|this, _, _, cx| {
                                this.save_selected_artboard(cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(bt.bg)
                    .child(self.source_editor.clone()),
            )
            .child({
                let show_sync_rate =
                    self.right_inspector_width >= 260.0 && !self.is_narrow_pane();
                div()
                    .h(px(26.0))
                    .px(px(10.0))
                    .flex_none()
                    .overflow_hidden()
                    .border_t_1()
                    .border_color(bt.border_faint)
                    .bg(bt.surface)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .font_family(font_mono)
                    .text_size(px(10.0))
                    .text_color(bt.text_faint)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("Ln {line}, Col {col} · {total_lines}L")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .when(show_sync_rate, |el| {
                                el.child(if self.manual_preview { "Manual" } else { "Live 250ms" })
                            })
                            .child(popover::kbd_hint(bt, "⌘S")),
                    )
            })
            .into_any_element()
    }
}

// =============================================================================
// Visual & Pure Helpers
// =============================================================================

fn figcraft_accent(bt: &BezelTheme) -> Hsla {
    if bt.accent.s > 0.01 {
        bt.accent
    } else if bt.appearance.is_dark() {
        rgb(0x4c8dff).into()
    } else {
        rgb(0x2563eb).into()
    }
}

fn figcraft_canvas_colors(is_dark: bool) -> (Rgba, Rgba) {
    if is_dark {
        (rgb(0x121316), rgb(0x262832))
    } else {
        (rgb(0xeef0f4), rgb(0xd0d5df))
    }
}

/// Paints a lightweight FigCraft/Figma infinite 20px dot-grid background layer in GPUI.
fn render_dot_grid_background(is_dark: bool) -> AnyElement {
    let (bg_color, dot_color) = figcraft_canvas_colors(is_dark);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bw = f32::from(bounds.size.width);
            let bh = f32::from(bounds.size.height);
            if bw < 2.0 || bh < 2.0 {
                return;
            }
            window.with_content_mask(Some(ContentMask::new(bounds)), |window| {
                window.paint_quad(fill(bounds, bg_color));

                let step: f32 = 20.0;
                let dot_sz: f32 = 1.25;
                let start_x = f32::from(bounds.origin.x) + 10.0;
                let start_y = f32::from(bounds.origin.y) + 10.0;
                let max_x = f32::from(bounds.origin.x) + bw;
                let max_y = f32::from(bounds.origin.y) + bh;

                let mut painted = 0usize;
                let mut y = start_y;
                while y < max_y && painted < 6000 {
                    let mut x = start_x;
                    while x < max_x && painted < 6000 {
                        window.paint_quad(fill(
                            Bounds::new(point(px(x), px(y)), size(px(dot_sz), px(dot_sz))),
                            dot_color,
                        ));
                        x += step;
                        painted += 1;
                    }
                    y += step;
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

fn section_label(title: &str, bt: &BezelTheme) -> AnyElement {
    div()
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(bt.text_faint)
        .child(popover::tracked_upper(title))
        .into_any_element()
}

fn layer_kind_icon(kind: DesignLayerKind) -> Icon {
    match kind {
        DesignLayerKind::Frame => glyph::Frame.into(),
        DesignLayerKind::Text => glyph::Type.into(),
        DesignLayerKind::Button => glyph::Square.into(),
        DesignLayerKind::Input => glyph::SlidersHorizontal.into(),
        DesignLayerKind::Image => glyph::Image.into(),
        DesignLayerKind::Vector => glyph::Diamond.into(),
    }
}

fn layer_kind_color(kind: DesignLayerKind, bt: &BezelTheme) -> Hsla {
    match kind {
        DesignLayerKind::Frame => figcraft_accent(bt).opacity(0.85),
        DesignLayerKind::Text => bt.text_muted,
        DesignLayerKind::Button => bt.success,
        DesignLayerKind::Input => bt.warning,
        DesignLayerKind::Image => figcraft_accent(bt),
        DesignLayerKind::Vector => rgb(0xa78bfa).into(),
    }
}

fn build_layer_css_selector(layer: &DesignLayerNode) -> String {
    if let Some(rest) = layer.name.strip_prefix('#') {
        format!("#{rest}")
    } else if let Some((_, id_part)) = layer.name.split_once('#') {
        format!("{}#{id_part}", layer.tag)
    } else if !layer.classes.is_empty() {
        format!("{}.{}", layer.tag, layer.classes.join("."))
    } else {
        layer.tag.clone()
    }
}

fn native_preview_available(mockup: Option<&MockupFile>) -> bool {
    is_native_webview_supported() && mockup.is_none_or(|file| file.kind == MockupFileKind::Html)
}

fn design_agent_prompt(design_id: &str, artboard_id: &str, layer_id: Option<&str>, request: &str) -> String {
    use std::fmt::Write as _;

    let mut prompt = format!("Design ID: {design_id}\nArtboard ID: {artboard_id}\n");
    if let Some(layer_id) = layer_id {
        let _ = writeln!(prompt, "Layer ID: {layer_id}");
    }
    let request = if request.is_empty() { "Polish this artboard." } else { request };
    let _ = write!(
        prompt,
        "\nUse design_list to locate the target if needed, design_inspect to read it, \
         and design_update with the revision from inspection to apply changes.\n\nRequest: {request}",
    );
    prompt
}

fn viewport_short_label(vp: DesignViewport) -> &'static str {
    match vp {
        DesignViewport::Desktop => "Desktop",
        DesignViewport::Laptop => "Laptop",
        DesignViewport::Tablet => "Tablet",
        DesignViewport::Phone => "Mobile",
    }
}

fn render_dim_box(axis: &'static str, value: &str, bt: &BezelTheme) -> AnyElement {
    div()
        .flex_1()
        .min_w_0()
        .h(px(26.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .bg(bt.surface_card)
        .border_1()
        .border_color(bt.border_faint)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(bt.text_faint)
                .child(axis),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_family(ui_font_mono(bt))
                .text_color(bt.text)
                .truncate()
                .child(value.to_string()),
        )
        .into_any_element()
}

fn escape_html_text(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_html_attr(input: &str) -> String {
    escape_html_text(input)
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn escape_js_string(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
}


#[allow(clippy::too_many_arguments)]
fn compute_studio_signature(
    kind: &str,
    label: &str,
    payload: &str,
    vw: u32,
    vh: u32,
    is_dark: bool,
    mode: RenderMode,
    nonce: u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    kind.hash(&mut hasher);
    label.hash(&mut hasher);
    payload.hash(&mut hasher);
    vw.hash(&mut hasher);
    vh.hash(&mut hasher);
    is_dark.hash(&mut hasher);
    mode.hash(&mut hasher);
    nonce.hash(&mut hasher);
    hasher.finish()
}

fn studio_zoom_js(zoom: CanvasZoom) -> String {
    match zoom.fixed_scale() {
        Some(scale) => format!("{scale:.3}"),
        None => "null".to_string(),
    }
}

fn studio_layout_script(
    signature: u64,
    zoom: CanvasZoom,
    width: f32,
    height: f32,
    min_scale: f32,
) -> String {
    let zoom_js = studio_zoom_js(zoom);
    let total_height = height + 26.0;
    format!(
        r#"(function() {{
      var fixedScale = {zoom_js};
      var slot = document.getElementById('slot');
      var wrap = document.getElementById('wrap');
      function layout() {{
        var scale = fixedScale;
        if (scale === null) {{
          var availW = Math.max(200, window.innerWidth - 72);
          var availH = Math.max(200, window.innerHeight - 72);
          scale = Math.min(availW / {width}, availH / {total_height}, 1.0);
          scale = Math.max({min_scale}, scale);
        }}
        wrap.style.transform = 'scale(' + scale + ')';
        slot.style.width = Math.round({width} * scale) + 'px';
        slot.style.height = Math.round({total_height} * scale) + 'px';
      }}
      window.studioSetZoom = (documentId, scale) => {{
        if (documentId !== "{signature}" || scale === fixedScale) return;
        fixedScale = scale;
        layout();
      }};
      layout();
      window.addEventListener('resize', layout);
    }})();"#
    )
}

/// Wraps an HTML/CSS artboard inside a FigCraft dot-grid studio canvas with crisp
/// responsive viewport framing and smooth CSS zoom.
#[allow(clippy::too_many_arguments)]
fn build_artboard_studio_html(
    raw_html: &str,
    artboard_title: &str,
    viewport: DesignViewport,
    zoom: CanvasZoom,
    is_dark: bool,
    signature: u64,
    select_layers: bool,
    layer_id: Option<&str>,
) -> String {
    let (vw, vh) = viewport.dimensions();
    let (bg_color, dot_color, label_color, accent_color, border_color, chrome_bg, box_shadow) =
        if is_dark {
            (
                "#121316",
                "#262832",
                "#9499a8",
                "#4c8dff",
                "rgba(255, 255, 255, 0.09)",
                "#16171c",
                "0 28px 80px rgba(0, 0, 0, 0.48), 0 2px 10px rgba(0, 0, 0, 0.25)",
            )
        } else {
            (
                "#eef0f4",
                "#d0d5df",
                "#5d6473",
                "#2563eb",
                "rgba(15, 23, 42, 0.12)",
                "#ffffff",
                "0 18px 44px rgba(15, 23, 42, 0.10), 0 2px 8px rgba(15, 23, 42, 0.05)",
            )
        };

    let bootstrap = frame_bootstrap(signature, select_layers, accent_color);
    let effective_html = if select_layers {
        offline_preview_html_with_script(&marked_layer_html(raw_html), &bootstrap)
    } else {
        offline_preview_html_with_script(raw_html, &bootstrap)
    };
    let escaped_srcdoc = escape_html_attr(&effective_html);
    let escaped_title = escape_html_attr(artboard_title);
    let bridge = wrapper_bridge(signature, layer_id);
    let layout = studio_layout_script(signature, zoom, vw as f32, vh as f32, 0.18);

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<style>
  * {{ box-sizing: border-box; }}
  html, body {{
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    overflow: auto;
    background-color: {bg_color};
    background-image: radial-gradient({dot_color} 1.1px, transparent 1.1px);
    background-size: 20px 20px;
    font-family: "Geist", -apple-system, BlinkMacSystemFont, "Inter", sans-serif;
    color: {label_color};
  }}
  .stage {{
    min-width: 100%;
    min-height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 36px;
  }}
  .frame-slot {{
    position: relative;
    flex-shrink: 0;
  }}
  .artboard-wrap {{
    position: absolute;
    top: 0;
    left: 0;
    transform-origin: 0 0;
  }}
  .artboard-meta {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 8px;
    font-family: "Geist Mono", ui-monospace, monospace;
    font-size: 11.5px;
    font-weight: 500;
    letter-spacing: 0.01em;
    color: {accent_color};
  }}
  .artboard-meta span.dim {{
    font-size: 11px;
    opacity: 0.78;
    color: {label_color};
  }}
  .device-frame {{
    width: {vw}px;
    height: {vh}px;
    border-radius: 4px;
    outline: 1px solid {border_color};
    background: {chrome_bg};
    box-shadow: {box_shadow};
    overflow: hidden;
  }}
  iframe {{
    width: 100%;
    height: 100%;
    border: 0;
    display: block;
    background: #ffffff;
  }}
</style>
</head>
<body>
  <div class="stage" id="stage">
    <div class="frame-slot" id="slot">
      <div class="artboard-wrap" id="wrap">
        <div class="artboard-meta">
          <span>{escaped_title}</span>
          <span class="dim">{vw} × {vh}</span>
        </div>
        <div class="device-frame">
          <iframe id="studio-artboard" sandbox="allow-scripts" srcdoc="{escaped_srcdoc}" title="{escaped_title}"></iframe>
        </div>
      </div>
    </div>
  </div>
  <script>
    {bridge}
    {layout}
  </script>
</body>
</html>
"##,
        bg_color = bg_color,
        dot_color = dot_color,
        label_color = label_color,
        accent_color = accent_color,
        border_color = border_color,
        chrome_bg = chrome_bg,
        box_shadow = box_shadow,
        vw = vw,
        vh = vh,
        escaped_title = escaped_title,
        escaped_srcdoc = escaped_srcdoc,
        layout = layout,
        bridge = bridge,
    )
}

fn parse_svg_length_attr(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.ends_with('%') {
        return None;
    }
    let num_str: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '+' || *c == '-')
        .collect();
    let val = num_str.parse::<f32>().ok()?;
    (val.is_finite() && val > 0.0).then_some(val)
}

fn find_tag_attr_value<'a>(tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let needle = attr_name.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(tail) = lower.get(cursor..) {
        let rel = tail.find(&needle)?;
        let pos = cursor + rel;
        let prev_ok = pos == 0
            || lower
                .as_bytes()
                .get(pos - 1)
                .is_some_and(|b| b.is_ascii_whitespace());
        let after_pos = pos + needle.len();
        if prev_ok && let Some(rest) = tag.get(after_pos..) {
            let trimmed = rest.trim_start();
            if let Some(after_eq) = trimmed.strip_prefix('=') {
                let after_eq = after_eq.trim_start();
                if let Some(quote) = after_eq.chars().next()
                    && (quote == '"' || quote == '\'')
                {
                    let inner = after_eq.get(1..)?;
                    let end = inner.find(quote)?;
                    return inner.get(..end);
                }
            }
        }
        cursor = after_pos;
    }
    None
}

fn extract_svg_dimensions(svg: &str) -> Option<(f32, f32)> {
    let lower = svg.to_ascii_lowercase();
    let start = lower.find("<svg")?;
    let end_rel = lower.get(start..)?.find('>')?;
    let open_tag = svg.get(start..start + end_rel + 1)?;

    if let Some(vb) = find_tag_attr_value(open_tag, "viewBox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() >= 4
            && nums[2].is_finite()
            && nums[3].is_finite()
            && nums[2] > 0.0
            && nums[3] > 0.0
        {
            return Some((nums[2].clamp(16.0, 16000.0), nums[3].clamp(16.0, 16000.0)));
        }
    }

    let w = find_tag_attr_value(open_tag, "width").and_then(parse_svg_length_attr)?;
    let h = find_tag_attr_value(open_tag, "height").and_then(parse_svg_length_attr)?;
    Some((w.clamp(16.0, 16000.0), h.clamp(16.0, 16000.0)))
}

/// Wraps a workspace `.svg` mockup file in a crisp FigCraft dot-grid studio canvas with
/// responsive Fit/50%/75%/100%/125%/150% vector zoom, isolating untrusted SVG markup inside a
/// script-disabled `<iframe sandbox="" srcdoc="...">`.
fn build_svg_studio_html(
    raw_svg: &str,
    rel_path: &str,
    zoom: CanvasZoom,
    is_dark: bool,
    signature: u64,
) -> String {
    let (bg_color, dot_color, label_color, border_color, card_bg, box_shadow) = if is_dark {
        (
            "#121316",
            "#262832",
            "#9499a8",
            "rgba(255, 255, 255, 0.09)",
            "#16171c",
            "0 28px 80px rgba(0, 0, 0, 0.48)",
        )
    } else {
        (
            "#eef0f4",
            "#d0d5df",
            "#5d6473",
            "rgba(15, 23, 42, 0.12)",
            "#ffffff",
            "0 18px 44px rgba(15, 23, 42, 0.10), 0 2px 8px rgba(15, 23, 42, 0.05)",
        )
    };
    let escaped_path = escape_html_text(rel_path);
    let escaped_title_attr = escape_html_attr(rel_path);
    let sanitized_svg = strip_svg_scripts(raw_svg);
    let (nat_w, nat_h) = extract_svg_dimensions(&sanitized_svg).unwrap_or((1200.0, 800.0));
    let dim_label = format!("SVG · {} × {}", nat_w.round() as u32, nat_h.round() as u32);
    let svg_srcdoc = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>html,body{{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background:transparent;display:flex;align-items:center;justify-content:center;}}svg{{display:block;width:100%;height:100%;}}</style></head><body>{sanitized_svg}</body></html>"
    );
    let escaped_srcdoc = escape_html_attr(&offline_preview_html(&svg_srcdoc));
    let bridge = wrapper_bridge(signature, None);
    let layout = studio_layout_script(signature, zoom, nat_w, nat_h, 0.12);

    format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<style>
  * {{ box-sizing: border-box; }}
  html, body {{
    margin: 0;
    padding: 0;
    width: 100%;
    height: 100%;
    overflow: auto;
    background-color: {bg_color};
    background-image: radial-gradient({dot_color} 1.1px, transparent 1.1px);
    background-size: 20px 20px;
    font-family: "Geist", -apple-system, BlinkMacSystemFont, "Inter", sans-serif;
    color: {label_color};
  }}
  .stage {{
    min-width: 100%;
    min-height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 36px;
  }}
  .frame-slot {{
    position: relative;
    flex-shrink: 0;
  }}
  .svg-wrap {{
    position: absolute;
    top: 0;
    left: 0;
    transform-origin: 0 0;
  }}
  .svg-meta {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 8px;
    font-family: "Geist Mono", ui-monospace, monospace;
    font-size: 11.5px;
    font-weight: 500;
    color: {label_color};
  }}
  .svg-meta span.dim {{
    font-size: 11px;
    opacity: 0.78;
  }}
  .svg-surface {{
    width: {nat_w}px;
    height: {nat_h}px;
    border-radius: 4px;
    border: 1px solid {border_color};
    background: {card_bg};
    box-shadow: {box_shadow};
    overflow: hidden;
  }}
  .svg-surface > iframe {{
    width: 100%;
    height: 100%;
    border: 0;
    display: block;
    background: transparent;
    pointer-events: none;
  }}
</style>
</head>
<body>
  <div class="stage">
    <div class="frame-slot" id="slot">
      <div class="svg-wrap" id="wrap">
        <div class="svg-meta">
          <span>{escaped_path}</span>
          <span class="dim" id="svg-dim">{dim_label}</span>
        </div>
        <div class="svg-surface" id="surface">
          <iframe sandbox="" srcdoc="{escaped_srcdoc}" title="{escaped_title_attr}" tabindex="-1"></iframe>
        </div>
      </div>
    </div>
  </div>
  <script>
    {bridge}
    {layout}
    window.webkit?.messageHandlers?.studio?.postMessage("{signature}:ready");
  </script>
</body>
</html>
"##,
        bg_color = bg_color,
        dot_color = dot_color,
        label_color = label_color,
        border_color = border_color,
        card_bg = card_bg,
        box_shadow = box_shadow,
        nat_w = nat_w,
        nat_h = nat_h,
        escaped_path = escaped_path,
        escaped_title_attr = escaped_title_attr,
        dim_label = dim_label,
        escaped_srcdoc = escaped_srcdoc,
        layout = layout,
        bridge = bridge,
    )
}

fn strip_svg_scripts(svg: &str) -> String {
    let lower = svg.to_ascii_lowercase();
    let mut out = String::with_capacity(svg.len());
    let mut cursor = 0usize;
    while let Some(tail) = lower.get(cursor..) {
        let Some(rel_start) = tail.find("<script") else {
            if let Some(rest) = svg.get(cursor..) {
                out.push_str(rest);
            }
            break;
        };
        let start = cursor + rel_start;
        if let Some(before) = svg.get(cursor..start) {
            out.push_str(before);
        }
        let Some(after_open) = lower.get(start..) else {
            break;
        };
        if let Some(rel_end) = after_open.find("</script>") {
            cursor = start + rel_end + "</script>".len();
        } else {
            break;
        }
    }
    out
}

/// Returns `(content_start, content_end)` byte ranges for every `<style...>...</style>`
/// block in `html`, skipping HTML comments (`<!-- ... -->`).
fn find_style_block_ranges(html: &str) -> Vec<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut ranges = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if lower.get(i..).is_some_and(|s| s.starts_with("<!--")) {
                if let Some(rel_end) = lower.get(i + 4..).and_then(|s| s.find("-->")) {
                    i = i + 4 + rel_end + 3;
                    continue;
                }
                break;
            }
            if lower.get(i..).is_some_and(|s| s.starts_with("<style")) {
                let after_tag = i + "<style".len();
                let boundary_ok = bytes
                    .get(after_tag)
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/');
                if boundary_ok
                    && let Some(gt_rel) = lower.get(after_tag..).and_then(|s| s.find('>'))
                {
                    let content_start = after_tag + gt_rel + 1;
                    if let Some(close_rel) =
                        lower.get(content_start..).and_then(|s| s.find("</style>"))
                    {
                        let content_end = content_start + close_rel;
                        ranges.push((content_start, content_end));
                        i = content_end + "</style>".len();
                        continue;
                    }
                    break;
                }
            }
        }
        i += 1;
    }

    ranges
}

/// Finds the byte range `(start, end)` of the first `:root { ... }` rule inside CSS text,
/// skipping CSS comments (`/* ... */`) and string literals.
fn find_css_root_rule(css: &str) -> Option<(usize, usize)> {
    let lower = css.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            if let Some(rel_end) = lower.get(i + 2..).and_then(|s| s.find("*/")) {
                i = i + 2 + rel_end + 2;
                continue;
            }
            return None;
        }
        if matches!(bytes[i], b'"' | b'\'') {
            let q = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                } else if bytes[i] == q {
                    i += 1;
                    break;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if bytes[i] == b':' && lower.get(i..).is_some_and(|s| s.starts_with(":root")) {
            let after = i + ":root".len();
            let after_ok = bytes
                .get(after)
                .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-'));
            if after_ok {
                let mut j = after;
                while j < bytes.len() {
                    if bytes[j].is_ascii_whitespace() {
                        j += 1;
                    } else if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
                        let rel_end = lower.get(j + 2..).and_then(|s| s.find("*/"))?;
                        j = j + 2 + rel_end + 2;
                    } else {
                        break;
                    }
                }
                if bytes.get(j) == Some(&b'{') {
                    let mut depth = 1usize;
                    let mut k = j + 1;
                    while k < bytes.len() && depth > 0 {
                        if bytes[k] == b'/' && bytes.get(k + 1) == Some(&b'*') {
                            if let Some(rel_end) = lower.get(k + 2..).and_then(|s| s.find("*/")) {
                                k = k + 2 + rel_end + 2;
                                continue;
                            }
                            return None;
                        }
                        if matches!(bytes[k], b'"' | b'\'') {
                            let q = bytes[k];
                            k += 1;
                            while k < bytes.len() {
                                if bytes[k] == b'\\' {
                                    k = (k + 2).min(bytes.len());
                                } else if bytes[k] == q {
                                    k += 1;
                                    break;
                                } else {
                                    k += 1;
                                }
                            }
                            continue;
                        }
                        if bytes[k] == b'{' {
                            depth += 1;
                        } else if bytes[k] == b'}' {
                            depth -= 1;
                            if depth == 0 {
                                return Some((i, k + 1));
                            }
                        }
                        k += 1;
                    }
                }
            }
        }
        i += 1;
    }

    None
}

fn applied_design_preset(html: &str) -> Option<DesignTokenPreset> {
    let root = find_style_block_ranges(html).into_iter().find_map(|(start, end)| {
        let css = &html[start..end];
        let (start, end) = find_css_root_rule(css)?;
        Some(&css[start..end])
    })?;
    DesignTokenPreset::ALL.iter().copied().find(|preset| preset.css_root_block().trim() == root)
}

/// Injects or refreshes CSS custom properties (`:root { ... }`) for any [`DesignTokenPreset`]
/// strictly inside `<style...>...</style>` blocks of an artboard HTML document so `:root`
/// appearing in body text or HTML comments can never corrupt markup.
pub(crate) fn inject_design_tokens_into_html(html: &str, preset: DesignTokenPreset) -> String {
    let root_block = preset.css_root_block();
    let style_ranges = find_style_block_ranges(html);

    for &(content_start, content_end) in &style_ranges {
        if let Some(css) = html.get(content_start..content_end)
            && let Some((rel_start, rel_end)) = find_css_root_rule(css)
        {
            let abs_start = content_start + rel_start;
            let abs_end = content_start + rel_end;
            if let (Some(prefix), Some(suffix)) = (html.get(..abs_start), html.get(abs_end..)) {
                return format!("{prefix}{}{suffix}", root_block.trim_start());
            }
        }
    }

    if let Some(&(insert_at, _)) = style_ranges.first()
        && let (Some(prefix), Some(suffix)) = (html.get(..insert_at), html.get(insert_at..))
    {
        return format!("{prefix}\n{root_block}\n{suffix}");
    }

    let lower = html.to_ascii_lowercase();
    if let Some(head_end) = lower.find("</head>")
        && let (Some(prefix), Some(suffix)) = (html.get(..head_end), html.get(head_end..))
    {
        return format!("{prefix}  <style>\n{root_block}\n  </style>\n{suffix}");
    }

    format!("<style>\n{root_block}\n</style>\n{html}")
}

#[cfg(test)]
fn inject_m3_tokens_into_html(html: &str, dark: bool) -> String {
    inject_design_tokens_into_html(
        html,
        if dark {
            DesignTokenPreset::Material3Dark
        } else {
            DesignTokenPreset::Material3Light
        },
    )
}

impl Render for DesignStudioView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bt = bezel_theme(cx);
        let font_sans = ui_font_sans(&bt);
        let pane_id = self.pane_id;
        let pane_key = pane_id.0.as_u64_pair().0;
        let active_doc = self.active_design().cloned();
        let selected_mockup = self.selected_mockup().cloned();

        let toolbar = self.render_top_toolbar(
            active_doc.as_ref(),
            selected_mockup.as_ref(),
            &bt,
            cx,
        );
        let left_rail = self.render_left_rail(active_doc.as_ref(), &bt, cx);
        let center_stage = self.render_center_stage(
            active_doc.as_ref(),
            selected_mockup.as_ref(),
            &bt,
            cx,
        );
        let right_inspector = self.render_right_inspector(
            active_doc.as_ref(),
            selected_mockup.as_ref(),
            &bt,
            cx,
        );

        let notice_banner: Option<AnyElement> = self.status_notice.clone().map(|notice| {
            if notice.kind == NoticeKind::Danger {
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(4.0))
                    .flex_none()
                    .bg(bt.surface)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .child(
                        bt.error_strip(notice.message)
                            .mt(px(0.0))
                            .items_center()
                            .child(
                                bt.ghost(("ds-dismiss-err", pane_key))
                                    .size(px(20.0))
                                    .justify_center()
                                    .ml_auto()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.status_notice = None;
                                        cx.notify();
                                    }))
                                    .child(
                                        bicons::icon(glyph::X)
                                            .size(px(11.0))
                                            .text_color(bt.text_muted),
                                    ),
                            ),
                    )
                    .into_any_element()
            } else {
                let (dot_color, icon_glyph, bg_color, text_color) = match notice.kind {
                    NoticeKind::Success => (
                        bt.success,
                        glyph::Check,
                        bt.success.opacity(0.08),
                        bt.success_muted,
                    ),
                    NoticeKind::Info | NoticeKind::Danger => {
                        (figcraft_accent(&bt), glyph::Sparkles, bt.surface, bt.text)
                    }
                };
                div()
                    .w_full()
                    .h(px(28.0))
                    .px(px(12.0))
                    .flex_none()
                    .bg(bg_color)
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                bicons::icon(icon_glyph)
                                    .size(px(11.5))
                                    .text_color(dot_color),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(text_color)
                                    .truncate()
                                    .child(notice.message),
                            ),
                    )
                    .child(
                        bt.ghost(("ds-dismiss-notice", pane_key))
                            .size(px(18.0))
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.status_notice = None;
                                cx.notify();
                            }))
                            .child(
                                bicons::icon(glyph::X)
                                    .size(px(10.5))
                                    .text_color(bt.text_faint),
                            ),
                    )
                    .into_any_element()
            }
        });

        let left_handle: Option<AnyElement> = self.is_rail_open().then(|| {
            let drag_view = cx.entity().clone();
            let dragging = self.dragging_split == Some(DesignSplitSide::LeftRail);
            bt.split_handle(Axis::Horizontal, SplitStyle::Line { dragging })
                .id(("ds-split-left", pane_key))
                .on_drag(
                    DesignSplitDrag {
                        pane_key,
                        side: DesignSplitSide::LeftRail,
                    },
                    move |_, _, _, cx| {
                        drag_view.update(cx, |this, cx| {
                            this.dragging_split = Some(DesignSplitSide::LeftRail);
                            this.hide_studio_webview();
                            cx.notify();
                        });
                        cx.new(|_| Empty)
                    },
                )
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    let is_double = match event {
                        ClickEvent::Mouse(mouse) => {
                            mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                        }
                        _ => false,
                    };
                    if is_double {
                        this.left_rail_width = DEFAULT_LEFT_RAIL_WIDTH;
                        cx.notify();
                    }
                }))
                .into_any_element()
        });

        let right_handle: Option<AnyElement> = self.is_inspector_open().then(|| {
            let drag_view = cx.entity().clone();
            let dragging = self.dragging_split == Some(DesignSplitSide::RightInspector);
            bt.split_handle(Axis::Horizontal, SplitStyle::Line { dragging })
                .id(("ds-split-right", pane_key))
                .on_drag(
                    DesignSplitDrag {
                        pane_key,
                        side: DesignSplitSide::RightInspector,
                    },
                    move |_, _, _, cx| {
                        drag_view.update(cx, |this, cx| {
                            this.dragging_split = Some(DesignSplitSide::RightInspector);
                            this.hide_studio_webview();
                            cx.notify();
                        });
                        cx.new(|_| Empty)
                    },
                )
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    let is_double = match event {
                        ClickEvent::Mouse(mouse) => {
                            mouse.down.click_count >= 2 || mouse.up.click_count >= 2
                        }
                        _ => false,
                    };
                    if is_double {
                        this.right_inspector_width = DEFAULT_RIGHT_INSPECTOR_WIDTH;
                        cx.notify();
                    }
                }))
                .into_any_element()
        });

        // Width observer for clean auto-collapse in narrow split panes
        let width_cell = Rc::clone(&self.pane_width_px);
        let weak_self = cx.entity().downgrade();
        let width_observer = canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                let width = f32::from(bounds.size.width);
                if width > 1.0 {
                    let prev = width_cell.replace(width);
                    let crossed_inspector = (prev < NARROW_INSPECTOR_COLLAPSE_PX)
                        != (width < NARROW_INSPECTOR_COLLAPSE_PX);
                    let crossed_rail =
                        (prev < NARROW_RAIL_COLLAPSE_PX) != (width < NARROW_RAIL_COLLAPSE_PX);
                    let crossed_top =
                        (prev < COMPACT_TOPBAR_PX) != (width < COMPACT_TOPBAR_PX);
                    if crossed_inspector || crossed_rail || crossed_top {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            },
        )
        .w_full()
        .h(px(0.0));

        div()
            .id(("design-studio-view", pane_key))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .font_family(font_sans)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    focus_parent_window_view(window);
                    window.focus(&this.focus_handle, cx);
                    cx.emit(DesignViewEvent::Focused(pane_id));
                }),
            )
            .child(width_observer)
            .child(toolbar)
            .children(notice_banner)
            .child(
                div()
                    .id(("ds-columns", pane_key))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DesignSplitDrag>, _, cx| {
                            let drag = event.drag(cx);
                            if drag.pane_key != pane_key {
                                return;
                            }
                            let zoom = crate::theme::app_zoom().max(0.1);
                            match drag.side {
                                DesignSplitSide::LeftRail => {
                                    let next_w = (f32::from(
                                        event.event.position.x - event.bounds.left(),
                                    ) / zoom)
                                        .clamp(MIN_LEFT_RAIL_WIDTH, MAX_LEFT_RAIL_WIDTH);
                                    if (next_w - this.left_rail_width).abs() > 0.5 {
                                        this.left_rail_width = next_w;
                                        cx.notify();
                                    }
                                }
                                DesignSplitSide::RightInspector => {
                                    let next_w = (f32::from(
                                        event.bounds.right() - event.event.position.x,
                                    ) / zoom)
                                        .clamp(
                                            MIN_RIGHT_INSPECTOR_WIDTH,
                                            MAX_RIGHT_INSPECTOR_WIDTH,
                                        );
                                    if (next_w - this.right_inspector_width).abs() > 0.5 {
                                        this.right_inspector_width = next_w;
                                        cx.notify();
                                    }
                                }
                            }
                        },
                    ))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.dragging_split.take().is_some() {
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.dragging_split.take().is_some() {
                                cx.notify();
                            }
                        }),
                    )
                    .children(left_rail)
                    .children(left_handle)
                    .child(center_stage)
                    .children(right_handle)
                    .children(right_inspector),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_zoom_steps_and_labels() {
        assert_eq!(CanvasZoom::Fit.zoom_in(), CanvasZoom::Pct100);
        assert_eq!(CanvasZoom::Fit.zoom_out(), CanvasZoom::Pct75);
        assert_eq!(CanvasZoom::Pct100.zoom_in(), CanvasZoom::Pct125);
        assert_eq!(CanvasZoom::Pct125.zoom_in(), CanvasZoom::Pct150);
        assert_eq!(CanvasZoom::Pct150.zoom_in(), CanvasZoom::Pct150);
        assert_eq!(CanvasZoom::Pct50.zoom_out(), CanvasZoom::Pct50);
        assert_eq!(CanvasZoom::Pct125.fixed_scale(), Some(1.25));
        assert_eq!(CanvasZoom::Pct150.fixed_scale(), Some(1.50));
    }

    #[test]
    fn build_artboard_studio_html_embeds_iframe_dimensions_and_zoom() {
        let html = build_artboard_studio_html(
            "<h1>Hello \"World\"</h1>",
            "Home \"Canvas\"",
            DesignViewport::Phone,
            CanvasZoom::Pct75,
            true,
            23,
            true,
            None,
        );
        assert!(html.contains("width: 390px;"));
        assert!(html.contains("height: 844px;"));
        assert!(html.contains("var fixedScale = 0.750;"));
        assert!(html.contains("Hello &quot;World&quot;&lt;/h1&gt;"));
        assert!(html.contains("&lt;h1 data-studio-layer="));
        assert!(html.contains("Content-Security-Policy"));
        assert!(html.contains("sandbox=\"allow-scripts\""));
        assert!(!html.contains("allow-same-origin"));
        assert!(html.contains("title=\"Home &quot;Canvas&quot;\""));
        assert!(html.contains("#121316"));
    }

    #[test]
    fn build_svg_studio_html_sandboxes_svg_in_iframe_and_strips_scripts() {
        let raw = r##"<svg viewBox="0 0 800 600" onload="alert(2)"><script>alert(1)</script><rect width="800" height="600" fill="#141218"/></svg>"##;
        let wrapped = build_svg_studio_html(
            raw,
            "docs/mockups/figcraft/01-home.svg",
            CanvasZoom::Fit,
            true,
            23,
        );
        assert!(wrapped.contains("<iframe sandbox=\"\" srcdoc=\""));
        assert!(!wrapped.contains("allow-scripts"));
        assert!(!wrapped.contains("alert(1)"));
        assert!(!wrapped.contains("<rect width=\"800\""));
        assert!(wrapped.contains(
            "&lt;rect width=&quot;800&quot; height=&quot;600&quot; fill=&quot;#141218&quot;/&gt;"
        ));
        assert!(wrapped.contains("SVG · 800 × 600"));
        assert!(wrapped.contains("var fixedScale = null;"));
    }

    #[test]
    fn previews_do_not_add_layer_markers_to_controls() {
        let wrapped = build_artboard_studio_html(
            "<button>Toggle</button>", "Example", DesignViewport::Desktop, CanvasZoom::Fit,
            true, 31, false, None,
        );
        assert!(wrapped.contains("&lt;button&gt;Toggle&lt;/button&gt;"));
        assert!(wrapped.contains("Content-Security-Policy"));
        assert!(wrapped.contains("sandbox=\"allow-scripts\""));
        assert!(!wrapped.contains("allow-same-origin"));
    }

    #[test]
    fn preview_refresh_and_save_are_independent() {
        let mut board = CachedArtboard::from_html("<h1>Original</h1>".into());
        board.edit("<h1>Draft</h1>".into());
        assert_eq!(board.preview_html, "<h1>Original</h1>");
        assert!(board.refresh_preview());
        assert_eq!(board.preview_html, board.html);
        assert!(board.is_dirty());
        assert!(!board.refresh_preview());

        board.edit("<h1>Saved</h1>".into());
        board.mark_saved(board.html.clone());
        assert!(!board.is_dirty());
        assert_eq!(board.preview_html, "<h1>Draft</h1>");
        assert!(board.refresh_preview());
        assert!(!board.is_dirty());
    }

    #[test]
    fn undo_and_redo_compare_against_the_completed_save_snapshot() {
        let mut board = CachedArtboard::from_html("<h1>Saved</h1>".into());
        let edit = "<h1>Draft</h1>".to_owned();
        board.edit(edit.clone());
        assert!(board.is_dirty());
        board.edit("<h1>Saved</h1>".into()); // Undo while the draft is being saved.
        assert!(!board.is_dirty());
        board.mark_saved(edit.clone());
        assert!(board.is_dirty());
        board.edit(edit);
        assert!(!board.is_dirty());
    }

    #[test]
    fn queued_artboard_writes_only_block_conflicting_agent_updates() {
        let save = DesignIoOp::SaveArtboard {
            design_id: "checkout".into(),
            artboard_id: "confirm".into(),
            artboard_title: "Confirm".into(),
        };
        let scope = save.write_scope().unwrap();
        assert!(scope.conflicts("checkout", "confirm"));
        assert!(scope.conflicts("", ""));
        assert!(!scope.conflicts("checkout", "review"));
        assert!(!scope.conflicts("onboarding", "confirm"));
        let reload = DesignIoOp::LoadWorkspace { seed_if_empty: false, generation: 7 };
        assert!(reload.write_scope().is_none());
    }

    #[test]
    fn inject_design_tokens_ignores_root_outside_style_blocks() {
        let html = "<p>Uses :root tokens</p><style>.card { color: red; }</style>";
        let injected = inject_design_tokens_into_html(html, DesignTokenPreset::BezelDark);
        assert!(injected.starts_with("<p>Uses :root tokens</p><style>\n"));
        assert!(injected.contains("--bg: #060606;"));
        assert!(injected.contains(".card { color: red; }</style>"));

        let with_comment =
            "<!-- :root { --fake: #fff; } --><style>.btn { padding: 4px; }</style>";
        let injected_comment =
            inject_design_tokens_into_html(with_comment, DesignTokenPreset::EditorialPaper);
        assert!(injected_comment.starts_with("<!-- :root { --fake: #fff; } --><style>\n"));
        assert!(injected_comment.contains("--accent: #c25b38;"));
        assert!(injected_comment.contains(".btn { padding: 4px; }</style>"));

        let with_css_comment =
            "<style>/* :root note */ .card { color: blue; }</style>";
        let injected_css_comment =
            inject_design_tokens_into_html(with_css_comment, DesignTokenPreset::KuzgunMono);
        assert!(injected_css_comment.contains("/* :root note */ .card { color: blue; }</style>"));
        assert!(injected_css_comment.contains("--radius: 6px;"));
    }

    #[test]
    fn inject_m3_tokens_replaces_existing_root_or_inserts_into_style() {
        let existing =
            "<head><style>:root { --primary: #000000; } body { margin: 0; }</style></head>";
        let replaced = inject_m3_tokens_into_html(existing, true);
        assert!(replaced.contains("--primary: #d0bcff;"));
        assert!(!replaced.contains("#000000"));
        assert!(replaced.contains("body { margin: 0; }"));

        let no_root = "<html><head><title>Plain</title></head><body><h1>Hi</h1></body></html>";
        let inserted = inject_m3_tokens_into_html(no_root, false);
        assert!(inserted.contains("--primary: #6750a4;"));
        assert!(inserted.contains("<style>"));
    }

    #[test]
    fn design_token_presets_generate_distinct_valid_css_variables() {
        let bare = "<main><h1>Hello</h1></main>";
        for &preset in DesignTokenPreset::ALL {
            let injected = inject_design_tokens_into_html(bare, preset);
            assert!(
                injected.contains(":root {"),
                "preset {} missing :root block",
                preset.label()
            );
            assert!(
                injected.contains("--primary:"),
                "preset {} missing --primary token",
                preset.label()
            );
            assert!(injected.contains("<main><h1>Hello</h1></main>"));
        }

        let bezel_dark = inject_design_tokens_into_html(
            "<style>:root { --accent: #ff0000; } .card {}</style>",
            DesignTokenPreset::BezelDark,
        );
        assert!(bezel_dark.contains("--bg: #060606;"));
        assert!(bezel_dark.contains("--font-sans: \"Geist\""));
        assert!(!bezel_dark.contains("#ff0000"));
        assert!(bezel_dark.contains(".card {}"));

        let editorial =
            inject_design_tokens_into_html("<head></head>", DesignTokenPreset::EditorialPaper);
        assert!(editorial.contains("--bg: #f7f3eb;"));
        assert!(editorial.contains("--accent: #c25b38;"));

        let kuzgun =
            inject_design_tokens_into_html("<style>body{}</style>", DesignTokenPreset::KuzgunMono);
        assert!(kuzgun.contains("--bg: #09090b;"));
        assert!(kuzgun.contains("--radius: 6px;"));
    }
}
