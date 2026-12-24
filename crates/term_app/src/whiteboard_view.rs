use crate::components::{SubmitMode, TextArea, TextAreaEvent, TextInput, TextInputEvent};
use crate::theme::{AppThemeState, ui_font_sans};
use bezel::icons::{self as bicons, glyph};
use bezel::motion::Painter;
use bezel::theme::{Theme as BezelTheme, content_shadows, frame_shadows};
use bezel::ui::loaders::mini_gradient_spinner;
use bezel::ui::popover::{self, Popup};
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{status_dot};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Corners,
    CursorStyle, Edges, Entity, EventEmitter, FocusHandle, Focusable, Font, FontFeatures,
    FontStyle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent,
    LineCap, LineJoin, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    PathBuilder, PathStyle, Pixels, Point, Render, Rgba, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement, StrokeOptions, Styled, Subscription, Task, TextAlign, TextRun,
    Window, canvas, div, fill, outline, point, px, quad, size,
};
use std::cell::Cell;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use term_core::{
    AgentBackend, AgentEffort, AgentHarnessSettings, AgentMode, AgentRunStatus, AgentRunner,
    ArrowBinding, Arrowhead, Camera2D, FillStyle, MAX_CAMERA_ZOOM, MIN_CAMERA_ZOOM, PathCmd,
    ResizeHandle, Roughness, StrokeStyle, TranscriptItem, Vec2, WhiteboardDocument,
    WhiteboardElement, WhiteboardElementKind, WhiteboardHistory, WhiteboardSummary,
    WhiteboardTemplate, WorldRect, arrowhead_paths, build_pi_diagram_prompt,
    compile_mermaid_to_whiteboard, create_whiteboard_file, delete_whiteboard_file,
    elements_in_marquee, ellipse_polygon, export_whiteboard_svg, extract_mermaid_block,
    find_snap_target, hachure_fill_polygon, hit_test_element, hit_test_resize_handle,
    list_whiteboards, load_whiteboard, recompute_bound_arrows, resize_handle_positions,
    rough_diamond, rough_ellipse,
    rough_polyline, rough_rectangle, save_whiteboard, selection_bounds, simplify_freedraw_points,
};

// ============================================================================
// Constants & Palettes
// ============================================================================

const AUTOSAVE_DEBOUNCE_MS: u64 = 600;
const STATUS_TOAST_MS: u64 = 2800;
const PI_POLL_INTERVAL_MS: u64 = 150;
const MIN_SHAPE_SIZE: f64 = 12.0;
const DEFAULT_CLICK_SHAPE_W: f64 = 156.0;
const DEFAULT_CLICK_SHAPE_H: f64 = 72.0;
const DEFAULT_STICKY_W: f64 = 196.0;
const DEFAULT_STICKY_H: f64 = 132.0;
const DEFAULT_FRAME_W: f64 = 320.0;
const DEFAULT_FRAME_H: f64 = 220.0;

const STROKE_SWATCHES: &[(&str, &str)] = &[
    ("#1e1e1e", "Ink"),
    ("#e03131", "Red"),
    ("#2f9e44", "Green"),
    ("#1971c2", "Blue"),
    ("#f08c00", "Amber"),
    ("#9c36b5", "Purple"),
    ("#0c8599", "Cyan"),
];

const FILL_SWATCHES: &[(&str, &str)] = &[
    ("transparent", "None"),
    ("#ffc9c9", "Rose"),
    ("#b2f2bb", "Mint"),
    ("#a5d8ff", "Sky"),
    ("#ffec99", "Butter"),
    ("#eebefa", "Lavender"),
    ("#99e9f2", "Aqua"),
];

const STROKE_WIDTH_PRESETS: &[(f64, &str)] = &[(1.5, "Thin"), (2.5, "Bold"), (4.0, "Heavy")];
const OPACITY_PRESETS: &[u8] = &[25, 50, 75, 100];

const PI_SUGGESTION_CHIPS: &[(&str, &str)] = &[
    (
        "Repo Architecture",
        "Diagram the crate and module architecture of this repository",
    ),
    (
        "Request Lifecycle",
        "Diagram the end-to-end request and data flow lifecycle",
    ),
    (
        "State Machine",
        "Diagram the main application state machine and transitions",
    ),
];

const STARTER_MERMAID_SNIPPET: &str = "\
flowchart LR
  subgraph Client[Client & UI]
    UI[GPUI Canvas] --> State[Document Store]
  end
  subgraph Core[Engine]
    State --> Rough[Rough.js Math]
    Rough --> Export[SVG & Excalidraw]
  end";

// ============================================================================
// Public Event & Tool Types
// ============================================================================

#[derive(Debug, Clone)]
pub enum WhiteboardViewEvent {
    ToolLock(PathBuf, bool),
    OpenFile(PathBuf),
    StatusNotice(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WhiteboardTool {
    #[default]
    Select,
    Hand,
    Rectangle,
    Diamond,
    Ellipse,
    Arrow,
    Line,
    Freedraw,
    Text,
    StickyNote,
    Frame,
    Eraser,
}

impl WhiteboardTool {
    pub const ALL: &'static [Self] = &[
        Self::Select,
        Self::Hand,
        Self::Rectangle,
        Self::Diamond,
        Self::Ellipse,
        Self::Arrow,
        Self::Line,
        Self::Freedraw,
        Self::Text,
        Self::StickyNote,
        Self::Frame,
        Self::Eraser,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Hand => "Hand (Pan)",
            Self::Rectangle => "Rectangle",
            Self::Diamond => "Diamond",
            Self::Ellipse => "Ellipse",
            Self::Arrow => "Arrow",
            Self::Line => "Line",
            Self::Freedraw => "Draw",
            Self::Text => "Text",
            Self::StickyNote => "Sticky Note",
            Self::Frame => "Frame",
            Self::Eraser => "Eraser",
        }
    }

    pub fn shortcut_hint(self) -> &'static str {
        match self {
            Self::Select => "1",
            Self::Hand => "H",
            Self::Rectangle => "2",
            Self::Diamond => "3",
            Self::Ellipse => "4",
            Self::Arrow => "5",
            Self::Line => "6",
            Self::Freedraw => "7",
            Self::Text => "8",
            Self::StickyNote => "9",
            Self::Frame => "F",
            Self::Eraser => "E",
        }
    }

    pub fn tooltip_shortcut(self) -> &'static str {
        match self {
            Self::Select => "1 / V",
            Self::Hand => "H",
            Self::Rectangle => "2 / R",
            Self::Diamond => "3 / D",
            Self::Ellipse => "4 / O",
            Self::Arrow => "5 / A",
            Self::Line => "6 / L",
            Self::Freedraw => "7 / P",
            Self::Text => "8 / T",
            Self::StickyNote => "9 / S",
            Self::Frame => "F",
            Self::Eraser => "E",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.to_ascii_lowercase().as_str() {
            "1" | "v" => Some(Self::Select),
            "h" => Some(Self::Hand),
            "2" | "r" => Some(Self::Rectangle),
            "3" | "d" => Some(Self::Diamond),
            "4" | "o" => Some(Self::Ellipse),
            "5" | "a" => Some(Self::Arrow),
            "6" | "l" => Some(Self::Line),
            "7" | "p" => Some(Self::Freedraw),
            "8" | "t" => Some(Self::Text),
            "9" | "s" => Some(Self::StickyNote),
            "f" => Some(Self::Frame),
            "e" => Some(Self::Eraser),
            _ => None,
        }
    }

    pub fn is_drawing_tool(self) -> bool {
        !matches!(self, Self::Select | Self::Hand | Self::Eraser)
    }

    fn glyph(self) -> &'static [u8] {
        match self {
            Self::Select => glyph::MousePointer2,
            Self::Hand => glyph::Hand,
            Self::Rectangle => glyph::Square,
            Self::Diamond => glyph::Diamond,
            Self::Ellipse => glyph::Circle,
            Self::Arrow => glyph::ArrowUpRight,
            Self::Line => glyph::Minus,
            Self::Freedraw => glyph::Pencil,
            Self::Text => glyph::Type,
            Self::StickyNote => glyph::StickyNote,
            Self::Frame => glyph::Frame,
            Self::Eraser => glyph::Eraser,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PiPopoverTab {
    #[default]
    AskPi,
    Mermaid,
}

#[derive(Debug, Clone, PartialEq)]
struct DrawingStyle {
    stroke_color: String,
    background_color: String,
    fill_style: FillStyle,
    stroke_width: f64,
    stroke_style: StrokeStyle,
    roughness: u8,
    roundness: bool,
    opacity: u8,
    end_arrowhead: Arrowhead,
}

impl Default for DrawingStyle {
    fn default() -> Self {
        Self {
            stroke_color: "#1e1e1e".to_string(),
            background_color: "transparent".to_string(),
            fill_style: FillStyle::Hachure,
            stroke_width: 2.0,
            stroke_style: StrokeStyle::Solid,
            roughness: 1,
            roundness: true,
            opacity: 100,
            end_arrowhead: Arrowhead::Arrow,
        }
    }
}

#[derive(Debug, Clone)]
enum InteractionMode {
    Idle,
    Panning {
        last_screen: Vec2,
    },
    Creating {
        element: Box<WhiteboardElement>,
        origin_world: Vec2,
        snap_target: Option<(String, Vec2)>,
    },
    DraggingSelection {
        start_world: Vec2,
        initial_elements: Vec<WhiteboardElement>,
        moved: bool,
        undo_pushed: bool,
    },
    ResizingSelection {
        handle: ResizeHandle,
        start_world: Vec2,
        initial_bounds: WorldRect,
        initial_elements: Vec<WhiteboardElement>,
        moved: bool,
    },
    MarqueeSelecting {
        start_world: Vec2,
        current_world: Vec2,
        additive: bool,
        initial_selected: Vec<String>,
    },
    Erasing {
        snapshot_pushed: bool,
        erased_any: bool,
    },
}

// ============================================================================
// Adaptive Color & Geometry Helpers
// ============================================================================

fn parse_hex_color(raw: &str) -> Option<Hsla> {
    let hex = raw.trim().strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    let (r, g, b, a) = match hex.len() {
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            (r, g, b, 255u8)
        }
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            (r, g, b, 255u8)
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            (r, g, b, a)
        }
        _ => return None,
    };
    Some(
        Rgba {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: f32::from(a) / 255.0,
        }
        .into(),
    )
}

fn is_default_ink_hex(raw: &str) -> bool {
    let t = raw.trim().to_ascii_lowercase();
    t.is_empty() || matches!(t.as_str(), "#1e1e1e" | "#000000" | "#000" | "#111" | "#111111")
}

fn adapt_stroke_color(raw: &str, dark_mode: bool, ink_text: Hsla) -> Hsla {
    if is_default_ink_hex(raw) {
        return if dark_mode {
            ink_text
        } else {
            parse_hex_color("#1e1e1e").unwrap_or(ink_text)
        };
    }
    let Some(mut color) = parse_hex_color(raw) else {
        return ink_text;
    };
    if dark_mode && color.l < 0.50 {
        color.l = (color.l + 0.24).clamp(0.54, 0.78);
    }
    color
}

fn adapt_fill_color(
    raw: &str,
    fill_style: FillStyle,
    kind: WhiteboardElementKind,
    dark_mode: bool,
) -> Option<Hsla> {
    let trimmed = raw.trim();
    if fill_style == FillStyle::None
        || trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("transparent")
    {
        return None;
    }
    let mut color = parse_hex_color(trimmed)?;
    if kind == WhiteboardElementKind::StickyNote {
        // Keep warm pastel sticky paper look in both light and dark modes
        if dark_mode {
            color.l = color.l.clamp(0.74, 0.88);
        }
        return Some(color);
    }
    if dark_mode {
        match fill_style {
            FillStyle::Solid => {
                // Soft translucent tint in dark mode so light ink labels stay crisp
                color.l = (color.l * 0.48).clamp(0.18, 0.42);
                color.a *= 0.85;
            }
            FillStyle::Hachure | FillStyle::CrossHatch => {
                color.l = color.l.clamp(0.55, 0.78);
                color.a *= 0.55;
            }
            FillStyle::None => return None,
        }
    } else if matches!(fill_style, FillStyle::Hachure | FillStyle::CrossHatch) {
        color.a *= 0.90;
    }
    Some(color)
}

fn snap_value(val: f64, grid_size: f64) -> f64 {
    if grid_size <= 0.0 {
        val
    } else {
        (val / grid_size).round() * grid_size
    }
}

fn snap_vec2(pt: Vec2, enabled: bool, grid_size: f64) -> Vec2 {
    if enabled {
        Vec2::new(snap_value(pt.x, grid_size), snap_value(pt.y, grid_size))
    } else {
        pt
    }
}

fn constrain_rect_drag(origin: Vec2, current: Vec2, shift: bool) -> WorldRect {
    let dx = current.x - origin.x;
    let dy = current.y - origin.y;
    if shift {
        let side = dx.abs().max(dy.abs());
        let x2 = origin.x + if dx >= 0.0 { side } else { -side };
        let y2 = origin.y + if dy >= 0.0 { side } else { -side };
        WorldRect::from_min_max(origin.x, origin.y, x2, y2)
    } else {
        WorldRect::from_min_max(origin.x, origin.y, current.x, current.y)
    }
}

fn constrain_line_endpoint(origin: Vec2, current: Vec2, shift: bool) -> Vec2 {
    if !shift {
        return current;
    }
    let delta = current - origin;
    let len = delta.length();
    if len <= 1e-6 {
        return current;
    }
    let angle = delta.y.atan2(delta.x);
    let step = std::f64::consts::FRAC_PI_4;
    let snapped = (angle / step).round() * step;
    Vec2::new(
        origin.x + len * snapped.cos(),
        origin.y + len * snapped.sin(),
    )
}

fn wrap_text_lines(text: &str, max_chars_per_line: usize) -> Vec<String> {
    let limit = max_chars_per_line.max(6);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        for word in raw_line.split_whitespace() {
            if current.is_empty() {
                current.push_str(word);
            } else if current.chars().count() + 1 + word.chars().count() <= limit {
                current.push(' ');
                current.push_str(word);
            } else {
                out.push(current);
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn shape_fill_polygon_world(el: &WhiteboardElement) -> Option<Vec<Vec2>> {
    let b = el.world_bounds();
    match el.kind {
        WhiteboardElementKind::Rectangle | WhiteboardElementKind::StickyNote => Some(vec![
            Vec2::new(b.min_x(), b.min_y()),
            Vec2::new(b.max_x(), b.min_y()),
            Vec2::new(b.max_x(), b.max_y()),
            Vec2::new(b.min_x(), b.max_y()),
        ]),
        WhiteboardElementKind::Diamond => {
            let c = b.center();
            Some(vec![
                Vec2::new(c.x, b.min_y()),
                Vec2::new(b.max_x(), c.y),
                Vec2::new(c.x, b.max_y()),
                Vec2::new(b.min_x(), c.y),
            ])
        }
        WhiteboardElementKind::Ellipse => Some(ellipse_polygon(
            b.center().x,
            b.center().y,
            b.width * 0.5,
            b.height * 0.5,
            24,
        )),
        _ => None,
    }
}

fn apply_style_to_selected(
    elements: &mut [WhiteboardElement],
    selected_ids: &[String],
    mut f: impl FnMut(&mut WhiteboardElement),
) -> bool {
    if selected_ids.is_empty() {
        return false;
    }
    let set: HashSet<&str> = selected_ids.iter().map(String::as_str).collect();
    let mut changed = false;
    for el in elements.iter_mut() {
        if !el.is_deleted && set.contains(el.id.as_str()) {
            f(el);
            changed = true;
        }
    }
    changed
}

fn reorder_selected_elements(
    elements: &mut Vec<WhiteboardElement>,
    selected_ids: &[String],
    action: LayerAction,
) -> bool {
    if selected_ids.is_empty() || elements.len() < 2 {
        return false;
    }
    let set: HashSet<&str> = selected_ids.iter().map(String::as_str).collect();
    match action {
        LayerAction::SendToBack => {
            let mut back = Vec::with_capacity(elements.len());
            let mut rest = Vec::with_capacity(elements.len());
            for el in elements.drain(..) {
                if !el.is_deleted && set.contains(el.id.as_str()) {
                    back.push(el);
                } else {
                    rest.push(el);
                }
            }
            back.extend(rest);
            *elements = back;
            true
        }
        LayerAction::BringToFront => {
            let mut rest = Vec::with_capacity(elements.len());
            let mut front = Vec::with_capacity(elements.len());
            for el in elements.drain(..) {
                if !el.is_deleted && set.contains(el.id.as_str()) {
                    front.push(el);
                } else {
                    rest.push(el);
                }
            }
            rest.extend(front);
            *elements = rest;
            true
        }
        LayerAction::SendBackward => {
            let mut moved = false;
            for i in 1..elements.len() {
                if !elements[i].is_deleted
                    && set.contains(elements[i].id.as_str())
                    && !set.contains(elements[i - 1].id.as_str())
                {
                    elements.swap(i, i - 1);
                    moved = true;
                }
            }
            moved
        }
        LayerAction::BringForward => {
            let mut moved = false;
            for i in (0..elements.len().saturating_sub(1)).rev() {
                if !elements[i].is_deleted
                    && set.contains(elements[i].id.as_str())
                    && !set.contains(elements[i + 1].id.as_str())
                {
                    elements.swap(i, i + 1);
                    moved = true;
                }
            }
            moved
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayerAction {
    SendToBack,
    SendBackward,
    BringForward,
    BringToFront,
}

fn tool_lock_for(path: Option<&Path>, settings: &term_core::AppSettings) -> bool {
    path.and_then(|path| settings.whiteboard_lock_by_path.get(path))
        .copied()
        .unwrap_or(settings.whiteboard_tool_lock)
}

fn board_title_from_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled")
        .to_string()
}

// ============================================================================
// WhiteboardView Struct & Public API
// ============================================================================

pub struct WhiteboardView {
    pub focus_handle: FocusHandle,
    root_dir: PathBuf,
    current_file: Option<PathBuf>,
    board_title: String,
    boards: Vec<WhiteboardSummary>,
    doc: WhiteboardDocument,
    camera: Camera2D,
    history: WhiteboardHistory,
    selected_ids: Vec<String>,
    tool: WhiteboardTool,
    tool_locked: bool,
    style: DrawingStyle,
    interaction: InteractionMode,
    space_held: bool,
    canvas_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    needs_initial_fit: bool,
    dirty: bool,
    saving: bool,
    autosave_generation: u64,
    _autosave_task: Option<Task<()>>,

    // Inline label editor
    editing_element_id: Option<String>,
    editing_was_new_text: bool,
    inline_text_input: Entity<TextInput>,

    // Popovers
    board_menu_popup: Popup<()>,
    new_board_title_input: Entity<TextInput>,
    new_board_template: WhiteboardTemplate,
    pi_diagram_popup: Popup<()>,
    pi_tab: PiPopoverTab,
    pi_prompt_input: Entity<TextInput>,
    mermaid_input: Entity<TextArea>,
    help_popup: Popup<()>,

    // Pi Agent runner
    agent_config: AgentHarnessSettings,
    pi_runner: Arc<AgentRunner>,
    pi_running: bool,
    pi_status_text: Option<String>,
    pi_error: Option<String>,
    _pi_poll_task: Option<Task<()>>,

    // Status toast
    status_toast: Option<String>,
    toast_generation: u64,
    _toast_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WhiteboardViewEvent> for WhiteboardView {}

impl Focusable for WhiteboardView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WhiteboardView {
    pub fn new(
        root_dir: PathBuf,
        initial_file: Option<PathBuf>,
        agent_config: AgentHarnessSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let mut subscriptions = vec![cx.observe_global::<AppThemeState>(|this, cx| {
            if let Some(path) = this.board_path() {
                this.tool_locked = tool_lock_for(Some(path), &cx.global::<AppThemeState>().settings);
                cx.notify();
            }
        })];
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }

        let inline_text_input = cx.new(|cx| {
            TextInput::new("Type label...", cx)
                .with_font_size(crate::theme::px(14.0))
                .with_font_weight(FontWeight::MEDIUM)
        });
        subscriptions.push(cx.subscribe_in(
            &inline_text_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.commit_inline_edit(window, cx),
                TextInputEvent::Cancel => this.cancel_inline_edit(window, cx),
                TextInputEvent::Changed => cx.notify(),
                _ => {}
            },
        ));

        let new_board_title_input = cx.new(|cx| {
            TextInput::new("New board name...", cx).with_font_size(crate::theme::px(12.0))
        });
        subscriptions.push(cx.subscribe_in(
            &new_board_title_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.create_new_board(cx),
                TextInputEvent::Cancel => {
                    popover::close_popup(this, cx, |v| &mut v.board_menu_popup);
                    window.focus(&this.focus_handle, cx);
                }
                _ => {}
            },
        ));

        let pi_prompt_input = cx.new(|cx| {
            TextInput::new("e.g. Diagram the crate architecture...", cx)
                .with_font_size(crate::theme::px(12.5))
        });
        subscriptions.push(cx.subscribe_in(
            &pi_prompt_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.run_pi_diagram_generation(cx),
                TextInputEvent::Cancel => {
                    popover::close_popup(this, cx, |v| &mut v.pi_diagram_popup);
                    window.focus(&this.focus_handle, cx);
                }
                _ => {}
            },
        ));

        let mermaid_input = cx.new(|cx| {
            let mut area = TextArea::new("flowchart TD\n  A[Client] --> B[Server]", cx)
                .with_font_size(crate::theme::px(12.0))
                .monospace(true)
                .submit_mode(SubmitMode::CmdEnter)
                .min_height(crate::theme::px(136.0))
                .max_height(crate::theme::px(220.0));
            area.set_value_clean(STARTER_MERMAID_SNIPPET, cx);
            area
        });
        subscriptions.push(cx.subscribe_in(
            &mermaid_input,
            window,
            |this, _, event: &TextAreaEvent, window, cx| match event {
                TextAreaEvent::Submit => this.insert_mermaid_from_input(cx),
                TextAreaEvent::Cancel => {
                    popover::close_popup(this, cx, |v| &mut v.pi_diagram_popup);
                    window.focus(&this.focus_handle, cx);
                }
                _ => {}
            },
        ));

        let pi_runner = Arc::new(AgentRunner::new(None, Arc::new(|| {})));

        let initial_title = initial_file
            .as_deref()
            .map(board_title_from_path)
            .unwrap_or_else(|| "Architecture".to_string());

        let mut view = Self {
            focus_handle,
            root_dir,
            current_file: initial_file.clone(),
            board_title: initial_title,
            boards: Vec::new(),
            doc: WhiteboardDocument::new(),
            camera: Camera2D::default(),
            history: WhiteboardHistory::default(),
            selected_ids: Vec::new(),
            tool: WhiteboardTool::Select,
            tool_locked: tool_lock_for(initial_file.as_deref(), &cx.global::<AppThemeState>().settings),
            style: DrawingStyle::default(),
            interaction: InteractionMode::Idle,
            space_held: false,
            canvas_bounds: Rc::new(Cell::new(None)),
            needs_initial_fit: true,
            dirty: false,
            saving: false,
            autosave_generation: 0,
            _autosave_task: None,
            editing_element_id: None,
            editing_was_new_text: false,
            inline_text_input,
            board_menu_popup: Popup::default(),
            new_board_title_input,
            new_board_template: WhiteboardTemplate::Blank,
            pi_diagram_popup: Popup::default(),
            pi_tab: PiPopoverTab::AskPi,
            pi_prompt_input,
            mermaid_input,
            help_popup: Popup::default(),
            agent_config,
            pi_runner,
            pi_running: false,
            pi_status_text: None,
            pi_error: None,
            _pi_poll_task: None,
            status_toast: None,
            toast_generation: 0,
            _toast_task: None,
            _subscriptions: subscriptions,
        };

        view.load_workspace_initial(initial_file, cx);
        view
    }

    pub fn set_agent_config(&mut self, config: AgentHarnessSettings, cx: &mut Context<Self>) {
        self.agent_config = config;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window) {
        let handle = self.focus_handle.clone();
        window.on_next_frame(move |window, cx| {
            window.focus(&handle, cx);
        });
    }

    pub(crate) fn board_path(&self) -> Option<&Path> {
        self.current_file.as_deref()
    }

    pub fn element_count(&self) -> usize {
        self.doc.active_element_count()
    }

    // ========================================================================
    // Async Disk I/O, Auto-Save & SVG Export
    // ========================================================================

    fn activate_board(&mut self, path: Option<PathBuf>, fallback_title: &str, cx: &App) {
        self.tool_locked = tool_lock_for(path.as_deref(), &cx.global::<AppThemeState>().settings);
        self.board_title = path
            .as_deref()
            .map(board_title_from_path)
            .unwrap_or_else(|| fallback_title.to_owned());
        self.current_file = path;
    }

    fn toggle_tool_lock(&mut self, cx: &mut Context<Self>) {
        self.tool_locked = !self.tool_locked;
        if let Some(path) = &self.current_file {
            cx.emit(WhiteboardViewEvent::ToolLock(path.clone(), self.tool_locked));
        }
        cx.notify();
    }

    fn load_workspace_initial(
        &mut self,
        initial_file: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let root_dir = self.root_dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let boards = list_whiteboards(&root_dir);
                    let target_path = initial_file
                        .filter(|p| p.exists())
                        .or_else(|| boards.first().map(|b| b.path.clone()));
                    let loaded = match target_path {
                        Some(path) => match load_whiteboard(&path) {
                            Ok(doc) => (Some(path), doc, None),
                            Err(err) => (
                                Some(path),
                                WhiteboardDocument::new(),
                                Some(format!("Could not parse board: {err}")),
                            ),
                        },
                        None => (
                            None,
                            WhiteboardTemplate::SystemArchitecture.build_document(),
                            None,
                        ),
                    };
                    (boards, loaded)
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                let (boards, (path, doc, err_msg)) = result;
                this.boards = boards;
                this.activate_board(path, "Architecture", cx);
                this.camera = Camera2D::new(
                    doc.app_state.camera_x,
                    doc.app_state.camera_y,
                    doc.app_state.camera_zoom,
                );
                let has_saved_camera = doc.app_state.camera_x.abs() > 1e-3
                    || doc.app_state.camera_y.abs() > 1e-3
                    || (doc.app_state.camera_zoom - 1.0).abs() > 1e-3;
                this.doc = doc;
                this.history.clear();
                this.selected_ids.clear();
                this.dirty = false;
                this.needs_initial_fit = !has_saved_camera && this.doc.active_element_count() > 0;
                if let Some(msg) = err_msg {
                    this.show_toast(msg, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_board_list(&mut self, cx: &mut Context<Self>) {
        let root_dir = self.root_dir.clone();
        cx.spawn(async move |this, cx| {
            let boards = cx
                .background_executor()
                .spawn(async move { list_whiteboards(&root_dir) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.boards = boards;
                cx.notify();
            });
        })
        .detach();
    }

    fn open_board(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        popover::close_popup(self, cx, |v| &mut v.board_menu_popup);
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { load_whiteboard(&load_path) })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(doc) => {
                    this.activate_board(Some(path), "Untitled", cx);
                    this.camera = Camera2D::new(
                        doc.app_state.camera_x,
                        doc.app_state.camera_y,
                        doc.app_state.camera_zoom,
                    );
                    let has_saved_camera = doc.app_state.camera_x.abs() > 1e-3
                        || doc.app_state.camera_y.abs() > 1e-3
                        || (doc.app_state.camera_zoom - 1.0).abs() > 1e-3;
                    this.doc = doc;
                    this.history.clear();
                    this.selected_ids.clear();
                    this.editing_element_id = None;
                    this.dirty = false;
                    this.needs_initial_fit =
                        !has_saved_camera && this.doc.active_element_count() > 0;
                    this.show_toast(format!("Opened {}", this.board_title), cx);
                    cx.notify();
                }
                Err(err) => {
                    this.show_toast(format!("Failed to load board: {err}"), cx);
                }
            });
        })
        .detach();
    }

    fn create_new_board(&mut self, cx: &mut Context<Self>) {
        let raw_title = self.new_board_title_input.read(cx).value().trim().to_string();
        let title = if raw_title.is_empty() {
            self.new_board_template.label().to_string()
        } else {
            raw_title
        };
        let template = self.new_board_template;
        let root_dir = self.root_dir.clone();
        self.new_board_title_input.update(cx, |input, cx| input.clear(cx));
        popover::close_popup(self, cx, |v| &mut v.board_menu_popup);

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let created = create_whiteboard_file(&root_dir, &title, template)?;
                    let boards = list_whiteboards(&root_dir);
                    Ok::<_, anyhow::Error>((created, boards))
                })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(((path, doc), boards)) => {
                    this.boards = boards;
                    this.activate_board(Some(path), "Untitled", cx);
                    this.doc = doc;
                    this.camera = Camera2D::default();
                    this.history.clear();
                    this.selected_ids.clear();
                    this.editing_element_id = None;
                    this.dirty = false;
                    this.needs_initial_fit = this.doc.active_element_count() > 0;
                    this.show_toast(format!("Created {}", this.board_title), cx);
                    cx.notify();
                }
                Err(err) => {
                    this.show_toast(format!("Create failed: {err}"), cx);
                }
            });
        })
        .detach();
    }

    fn delete_board(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let root_dir = self.root_dir.clone();
        let deleting_current = self.current_file.as_ref() == Some(&path);
        popover::close_popup(self, cx, |v| &mut v.board_menu_popup);

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    delete_whiteboard_file(&root_dir, &path)?;
                    let boards = list_whiteboards(&root_dir);
                    let next_loaded = if deleting_current {
                        if let Some(first) = boards.first() {
                            load_whiteboard(&first.path)
                                .ok()
                                .map(|doc| (Some(first.path.clone()), doc))
                        } else {
                            Some((None, WhiteboardDocument::new()))
                        }
                    } else {
                        None
                    };
                    Ok::<_, anyhow::Error>((boards, next_loaded))
                })
                .await;
            let _ = this.update(cx, |this, cx| match res {
                Ok((boards, next_loaded)) => {
                    this.boards = boards;
                    if let Some((next_path, next_doc)) = next_loaded {
                        this.activate_board(next_path, "Untitled", cx);
                        this.doc = next_doc;
                        this.camera = Camera2D::default();
                        this.history.clear();
                        this.selected_ids.clear();
                        this.dirty = false;
                        this.needs_initial_fit = this.doc.active_element_count() > 0;
                    }
                    this.show_toast("Board deleted", cx);
                    cx.notify();
                }
                Err(err) => {
                    this.show_toast(format!("Delete failed: {err}"), cx);
                }
            });
        })
        .detach();
    }

    fn sync_camera_into_doc(&mut self) {
        self.doc.app_state.camera_x = self.camera.x;
        self.doc.app_state.camera_y = self.camera.y;
        self.doc.app_state.camera_zoom = self.camera.zoom;
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.autosave_generation = self.autosave_generation.wrapping_add(1);
        let generation = self.autosave_generation;
        self._autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(AUTOSAVE_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.autosave_generation == generation && this.dirty {
                    this.save_now(false, cx);
                }
            });
        }));
    }

    fn save_now(&mut self, show_notice: bool, cx: &mut Context<Self>) {
        self.sync_camera_into_doc();
        let doc = self.doc.clone();
        let root_dir = self.root_dir.clone();
        let existing_path = self.current_file.clone();
        let title = self.board_title.clone();
        let save_gen = self.autosave_generation;
        self.saving = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let path = match existing_path {
                        Some(p) => {
                            save_whiteboard(&p, &doc)?;
                            p
                        }
                        None => {
                            let (p, _) = create_whiteboard_file(
                                &root_dir,
                                &title,
                                WhiteboardTemplate::Blank,
                            )?;
                            save_whiteboard(&p, &doc)?;
                            p
                        }
                    };
                    let boards = list_whiteboards(&root_dir);
                    Ok::<_, anyhow::Error>((path, boards))
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match res {
                    Ok((path, boards)) => {
                        this.current_file = Some(path.clone());
                        this.board_title = board_title_from_path(&path);
                        this.boards = boards;
                        if this.autosave_generation == save_gen {
                            this.dirty = false;
                        }
                        if show_notice {
                            this.show_toast(format!("Saved {}.excalidraw", this.board_title), cx);
                        }
                    }
                    Err(err) => {
                        this.show_toast(format!("Save failed: {err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_svg(&mut self, dark_mode: bool, cx: &mut Context<Self>) {
        let svg = export_whiteboard_svg(&self.doc, dark_mode);
        cx.write_to_clipboard(ClipboardItem::new_string(svg.clone()));

        let root_dir = self.root_dir.clone();
        let target_path = self
            .current_file
            .as_ref()
            .map(|p| p.with_extension("svg"))
            .unwrap_or_else(|| {
                term_core::whiteboards_dir(&root_dir)
                    .join(format!("{}.svg", self.board_title.to_lowercase().replace(' ', "-")))
            });

        let file_label = target_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("whiteboard.svg")
            .to_string();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if let Some(parent) = target_path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&target_path, svg)?;
                    Ok::<_, anyhow::Error>(target_path)
                })
                .await;

            let _ = this.update(cx, |this, cx| match res {
                Ok(_) => {
                    let msg = format!("Exported {file_label} & copied SVG");
                    this.show_toast(msg.clone(), cx);
                    cx.emit(WhiteboardViewEvent::StatusNotice(msg));
                }
                Err(err) => {
                    this.show_toast(format!("SVG copied (disk write failed: {err})"), cx);
                }
            });
        })
        .detach();
    }

    fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let text = msg.into();
        self.status_toast = Some(text);
        self.toast_generation = self.toast_generation.wrapping_add(1);
        let generation = self.toast_generation;
        self._toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(STATUS_TOAST_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.toast_generation == generation {
                    this.status_toast = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    // ========================================================================
    // Camera, Selection, History & Element Mutations
    // ========================================================================

    fn viewport_size(&self) -> (f64, f64) {
        if let Some(b) = self.canvas_bounds.get() {
            (
                f64::from(f32::from(b.size.width)).max(1.0),
                f64::from(f32::from(b.size.height)).max(1.0),
            )
        } else {
            (1200.0, 800.0)
        }
    }

    fn viewport_center_screen(&self) -> Vec2 {
        let (w, h) = self.viewport_size();
        Vec2::new(w * 0.5, h * 0.5)
    }

    fn event_to_local(&self, pos: Point<Pixels>) -> Vec2 {
        if let Some(b) = self.canvas_bounds.get() {
            Vec2::new(
                f64::from(f32::from(pos.x - b.origin.x)),
                f64::from(f32::from(pos.y - b.origin.y)),
            )
        } else {
            Vec2::new(f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)))
        }
    }

    fn grid_step(&self) -> f64 {
        f64::from(self.doc.app_state.grid_size.unwrap_or(20).max(4))
    }

    fn snap_world(&self, pt: Vec2) -> Vec2 {
        snap_vec2(pt, self.doc.app_state.snap_to_grid, self.grid_step())
    }

    fn zoom_by_factor(&mut self, factor: f64, anchor_screen: Vec2, cx: &mut Context<Self>) {
        let next = (self.camera.zoom * factor).clamp(MIN_CAMERA_ZOOM, MAX_CAMERA_ZOOM);
        self.camera.zoom_at(anchor_screen, next);
        cx.notify();
    }

    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        let center = self.viewport_center_screen();
        self.camera.zoom_at(center, 1.0);
        cx.notify();
    }

    fn fit_all_elements(&mut self, cx: &mut Context<Self>) {
        let (w, h) = self.viewport_size();
        self.camera.fit_elements(&self.doc.elements, w, h, 88.0);
        self.needs_initial_fit = false;
        cx.notify();
    }

    fn push_undo_snapshot(&mut self) {
        self.history.push(self.doc.elements.clone());
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if self.history.undo(&mut self.doc.elements) {
            self.prune_selection();
            self.schedule_autosave(cx);
            cx.notify();
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if self.history.redo(&mut self.doc.elements) {
            self.prune_selection();
            self.schedule_autosave(cx);
            cx.notify();
        }
    }

    fn prune_selection(&mut self) {
        let active: HashSet<&str> = self
            .doc
            .elements
            .iter()
            .filter(|e| !e.is_deleted)
            .map(|e| e.id.as_str())
            .collect();
        self.selected_ids.retain(|id| active.contains(id.as_str()));
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selected_ids = self
            .doc
            .elements
            .iter()
            .filter(|e| !e.is_deleted)
            .map(|e| e.id.clone())
            .collect();
        cx.notify();
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if self.selected_ids.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        let set: HashSet<String> = self.selected_ids.drain(..).collect();
        for el in &mut self.doc.elements {
            if set.contains(&el.id) {
                el.is_deleted = true;
            }
            if el
                .start_binding
                .as_ref()
                .is_some_and(|b| set.contains(&b.element_id))
            {
                el.start_binding = None;
            }
            if el
                .end_binding
                .as_ref()
                .is_some_and(|b| set.contains(&b.element_id))
            {
                el.end_binding = None;
            }
        }
        self.doc.elements.retain(|e| !e.is_deleted);
        self.schedule_autosave(cx);
        cx.notify();
    }

    fn duplicate_selected(&mut self, offset: Vec2, cx: &mut Context<Self>) {
        if self.selected_ids.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        let set: HashSet<&str> = self.selected_ids.iter().map(String::as_str).collect();
        let mut id_remap = std::collections::HashMap::new();
        let mut clones = Vec::new();
        for el in &self.doc.elements {
            if !el.is_deleted && set.contains(el.id.as_str()) {
                let mut cloned = el.clone();
                let new_id = WhiteboardElement::new_shape(
                    WhiteboardElementKind::Rectangle,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                )
                .id;
                id_remap.insert(el.id.clone(), new_id.clone());
                cloned.id = new_id;
                cloned.x += offset.x;
                cloned.y += offset.y;
                cloned.seed = cloned.seed.wrapping_add(17);
                clones.push(cloned);
            }
        }
        for cloned in &mut clones {
            if let Some(b) = &mut cloned.start_binding {
                if let Some(mapped) = id_remap.get(&b.element_id) {
                    b.element_id = mapped.clone();
                } else {
                    cloned.start_binding = None;
                }
            }
            if let Some(b) = &mut cloned.end_binding {
                if let Some(mapped) = id_remap.get(&b.element_id) {
                    b.element_id = mapped.clone();
                } else {
                    cloned.end_binding = None;
                }
            }
        }
        let new_ids: Vec<String> = clones.iter().map(|e| e.id.clone()).collect();
        self.doc.elements.extend(clones);
        recompute_bound_arrows(&mut self.doc.elements);
        self.selected_ids = new_ids;
        self.schedule_autosave(cx);
        cx.notify();
    }

    fn nudge_selected(&mut self, delta: Vec2, cx: &mut Context<Self>) {
        if self.selected_ids.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        let set: HashSet<&str> = self.selected_ids.iter().map(String::as_str).collect();
        for el in &mut self.doc.elements {
            if !el.is_deleted && set.contains(el.id.as_str()) {
                el.x += delta.x;
                el.y += delta.y;
            }
        }
        recompute_bound_arrows(&mut self.doc.elements);
        self.schedule_autosave(cx);
        cx.notify();
    }

    fn apply_layer_action(&mut self, action: LayerAction, cx: &mut Context<Self>) {
        if self.selected_ids.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        if reorder_selected_elements(&mut self.doc.elements, &self.selected_ids, action) {
            self.schedule_autosave(cx);
            cx.notify();
        }
    }

    fn sync_style_from_selection(&mut self) {
        let Some(first_id) = self.selected_ids.first() else {
            return;
        };
        if let Some(el) = self
            .doc
            .elements
            .iter()
            .find(|e| !e.is_deleted && &e.id == first_id)
        {
            self.style.stroke_color = el.stroke_color.clone();
            self.style.background_color = el.background_color.clone();
            self.style.fill_style = el.fill_style;
            self.style.stroke_width = el.stroke_width;
            self.style.stroke_style = el.stroke_style;
            self.style.roughness = el.roughness;
            self.style.roundness = el.roundness;
            self.style.opacity = el.opacity;
            if el.kind == WhiteboardElementKind::Arrow {
                self.style.end_arrowhead = el.end_arrowhead;
            }
        }
    }

    fn mutate_style(
        &mut self,
        update_default: impl FnOnce(&mut DrawingStyle),
        update_element: impl FnMut(&mut WhiteboardElement),
        cx: &mut Context<Self>,
    ) {
        update_default(&mut self.style);
        if !self.selected_ids.is_empty() {
            self.push_undo_snapshot();
            if apply_style_to_selected(&mut self.doc.elements, &self.selected_ids, update_element) {
                self.schedule_autosave(cx);
            }
        }
        cx.notify();
    }

    fn selection_has_arrow(&self) -> bool {
        if self.tool == WhiteboardTool::Arrow {
            return true;
        }
        let set: HashSet<&str> = self.selected_ids.iter().map(String::as_str).collect();
        self.doc
            .elements
            .iter()
            .any(|e| !e.is_deleted && set.contains(e.id.as_str()) && e.kind == WhiteboardElementKind::Arrow)
    }

    // ========================================================================
    // Inline Text Editing
    // ========================================================================

    fn start_inline_edit(
        &mut self,
        element_id: String,
        was_new_text: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_text = self
            .doc
            .elements
            .iter()
            .find(|e| !e.is_deleted && e.id == element_id)
            .and_then(|e| e.text.clone())
            .unwrap_or_default();

        self.editing_element_id = Some(element_id);
        self.editing_was_new_text = was_new_text;
        self.inline_text_input.update(cx, |input, cx| {
            input.set_value(initial_text, cx);
            input.select_all_text(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn commit_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(el_id) = self.editing_element_id.take() else {
            return;
        };
        let was_new = self.editing_was_new_text;
        self.editing_was_new_text = false;
        let value = self.inline_text_input.read(cx).value().trim().to_string();

        if let Some(idx) = self.doc.elements.iter().position(|e| e.id == el_id) {
            if self.doc.elements[idx].kind == WhiteboardElementKind::Text && value.is_empty() {
                if !was_new {
                    self.push_undo_snapshot();
                }
                self.doc.elements.remove(idx);
                self.selected_ids.retain(|id| id != &el_id);
                self.schedule_autosave(cx);
            } else {
                if !was_new {
                    self.push_undo_snapshot();
                }
                let el = &mut self.doc.elements[idx];
                el.text = if value.is_empty() { None } else { Some(value.clone()) };
                if el.kind == WhiteboardElementKind::Text {
                    let size = el.font_size.clamp(10.0, 96.0);
                    let max_chars = value
                        .lines()
                        .map(|l| l.chars().count())
                        .max()
                        .unwrap_or(1)
                        .max(1);
                    let lines = value.lines().count().max(1);
                    el.width = (max_chars as f64 * size * 0.62).max(48.0);
                    el.height = (lines as f64 * size * 1.35).max(size * 1.35);
                }
                self.schedule_autosave(cx);
            }
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn cancel_inline_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(el_id) = self.editing_element_id.take() else {
            return;
        };
        if self.editing_was_new_text {
            self.doc.elements.retain(|e| e.id != el_id);
            self.selected_ids.retain(|id| id != &el_id);
        }
        self.editing_was_new_text = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    // ========================================================================
    // Pi Agent & Mermaid Diagram Compiler
    // ========================================================================

    fn insert_compiled_elements(
        &mut self,
        new_elements: Vec<WhiteboardElement>,
        source_label: &str,
        cx: &mut Context<Self>,
    ) {
        if new_elements.is_empty() {
            self.pi_error = Some("No diagram nodes were detected in the Mermaid syntax.".to_string());
            cx.notify();
            return;
        }
        self.push_undo_snapshot();
        let inserted_count = new_elements.len();
        let new_ids: Vec<String> = new_elements.iter().map(|e| e.id.clone()).collect();
        self.doc.elements.extend(new_elements);
        self.selected_ids = new_ids;
        self.fit_all_elements(cx);
        self.schedule_autosave(cx);
        popover::close_popup(self, cx, |v| &mut v.pi_diagram_popup);
        self.pi_error = None;
        self.show_toast(
            format!("Inserted {inserted_count} editable shapes from {source_label}"),
            cx,
        );
        cx.notify();
    }

    fn insert_mermaid_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.mermaid_input.read(cx).value().to_string();
        let block = extract_mermaid_block(&raw).unwrap_or(raw);
        let origin = self.camera.screen_to_world(self.viewport_center_screen());
        let compiled = compile_mermaid_to_whiteboard(&block, origin);
        self.insert_compiled_elements(compiled, "Mermaid", cx);
    }

    fn run_pi_diagram_generation(&mut self, cx: &mut Context<Self>) {
        if self.pi_running {
            return;
        }
        let user_prompt = self.pi_prompt_input.read(cx).value().trim().to_string();
        if user_prompt.is_empty() {
            self.pi_error = Some("Enter a diagram request for Emu first.".to_string());
            cx.notify();
            return;
        }

        let workspace_name = self
            .root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();
        let full_prompt = build_pi_diagram_prompt(&user_prompt, &workspace_name);

        let backend = AgentBackend::Emu;

        self.pi_runner.clear_thread();
        self.pi_error = None;
        self.pi_running = true;
        self.pi_status_text = Some(format!("Asking {} to diagram...", backend.display_name()));

        if let Err(err) = self.pi_runner.send_prompt_with_config(
            backend,
            AgentMode::Plan,
            AgentEffort::Medium,
            &self.root_dir,
            full_prompt,
            &self.agent_config,
        ) {
            self.pi_running = false;
            self.pi_status_text = None;
            self.pi_error = Some(format!("Failed to launch {}: {err}", backend.display_name()));
            cx.notify();
            return;
        }

        let runner = Arc::clone(&self.pi_runner);
        self._pi_poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(PI_POLL_INTERVAL_MS))
                    .await;
                let snap = runner.snapshot();
                let still_running = matches!(snap.status, AgentRunStatus::Running);
                let update_res = this.update(cx, |this, cx| {
                    if !this.pi_running {
                        return false;
                    }
                    if still_running {
                        this.pi_status_text = snap
                            .last_activity_label
                            .clone()
                            .or_else(|| Some("Analyzing workspace...".to_string()));
                        cx.notify();
                        return true;
                    }

                    this.pi_running = false;
                    this.pi_status_text = None;

                    if let AgentRunStatus::Error(err_msg) = snap.status {
                        this.pi_error = Some(err_msg);
                        cx.notify();
                        return false;
                    }

                    // Extract Mermaid from latest AssistantText item or forward-concatenated assistant text
                    let mut extracted = None;
                    for item in snap.items.iter().rev() {
                        if let TranscriptItem::AssistantText { text, .. } = item {
                            extracted = extract_mermaid_block(text);
                            if extracted.is_some() {
                                break;
                            }
                        }
                    }
                    let mut combined = String::new();
                    for item in &snap.items {
                        if let TranscriptItem::AssistantText { text, .. } = item {
                            if !combined.is_empty() {
                                combined.push('\n');
                            }
                            combined.push_str(text);
                        }
                    }
                    let mermaid = extracted.or_else(|| extract_mermaid_block(&combined));
                    if let Some(block) = mermaid {
                        this.mermaid_input.update(cx, |area, cx| {
                            area.set_value_clean(block.clone(), cx);
                        });
                        let origin = this.camera.screen_to_world(this.viewport_center_screen());
                        let compiled = compile_mermaid_to_whiteboard(&block, origin);
                        if compiled.is_empty() {
                            this.pi_error = Some(
                                "Emu returned a Mermaid block, but no flowchart nodes were parsed."
                                    .to_string(),
                            );
                        } else {
                            this.insert_compiled_elements(compiled, "Emu", cx);
                        }
                    } else {
                        this.pi_error = Some(
                            "Emu finished without a Mermaid flowchart block. Try refining your prompt or pasting Mermaid directly."
                                .to_string(),
                        );
                    }
                    cx.notify();
                    false
                });
                match update_res {
                    Ok(true) => continue,
                    _ => break,
                }
            }
        }));
        cx.notify();
    }

    fn stop_pi_generation(&mut self, cx: &mut Context<Self>) {
        self.pi_runner.stop();
        self.pi_running = false;
        self.pi_status_text = None;
        self._pi_poll_task = None;
        cx.notify();
    }

    // ========================================================================
    // Mouse, Scroll & Keyboard Event Handlers
    // ========================================================================

    fn close_all_popovers(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        if self.board_menu_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.board_menu_popup);
            closed = true;
        }
        if self.pi_diagram_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.pi_diagram_popup);
            closed = true;
        }
        if self.help_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.help_popup);
            closed = true;
        }
        closed
    }

    fn make_new_element(&self, kind: WhiteboardElementKind, origin: Vec2) -> WhiteboardElement {
        match kind {
            WhiteboardElementKind::StickyNote => {
                let mut el = WhiteboardElement::new_sticky(origin.x, origin.y, 1.0, 1.0, "");
                if !self.style.background_color.eq_ignore_ascii_case("transparent") {
                    el.background_color = self.style.background_color.clone();
                }
                el.opacity = self.style.opacity;
                el
            }
            WhiteboardElementKind::Frame => {
                let mut el = WhiteboardElement::new_frame(origin.x, origin.y, 1.0, 1.0, "Frame");
                el.opacity = self.style.opacity;
                el
            }
            WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
                let mut el = WhiteboardElement::new_connector(kind, origin, origin);
                el.stroke_color = self.style.stroke_color.clone();
                el.stroke_width = self.style.stroke_width;
                el.stroke_style = self.style.stroke_style;
                el.roughness = self.style.roughness;
                el.opacity = self.style.opacity;
                if kind == WhiteboardElementKind::Arrow {
                    el.end_arrowhead = self.style.end_arrowhead;
                }
                el
            }
            WhiteboardElementKind::Freedraw => {
                let mut el = WhiteboardElement::new_freedraw(origin, vec![[0.0, 0.0]]);
                el.stroke_color = self.style.stroke_color.clone();
                el.stroke_width = self.style.stroke_width;
                el.opacity = self.style.opacity;
                el
            }
            _ => {
                let mut el = WhiteboardElement::new_shape(kind, origin.x, origin.y, 1.0, 1.0);
                el.stroke_color = self.style.stroke_color.clone();
                el.background_color = self.style.background_color.clone();
                el.fill_style = self.style.fill_style;
                el.stroke_width = self.style.stroke_width;
                el.stroke_style = self.style.stroke_style;
                el.roughness = self.style.roughness;
                el.roundness = self.style.roundness;
                el.opacity = self.style.opacity;
                el
            }
        }
    }

    fn handle_canvas_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_element_id.is_some() {
            self.commit_inline_edit(window, cx);
        }
        self.close_all_popovers(cx);
        window.focus(&self.focus_handle, cx);

        let local = self.event_to_local(event.position);
        let world_raw = self.camera.screen_to_world(local);
        let world = self.snap_world(world_raw);

        // Middle click, Hand tool, or Space+Left starts panning
        if event.button == MouseButton::Middle
            || (event.button == MouseButton::Left
                && (self.tool == WhiteboardTool::Hand || self.space_held))
        {
            self.interaction = InteractionMode::Panning { last_screen: local };
            cx.notify();
            return;
        }

        if event.button != MouseButton::Left {
            return;
        }

        let tol_world = 8.0 / self.camera.zoom.max(0.2);

        match self.tool {
            WhiteboardTool::Hand => {
                self.interaction = InteractionMode::Panning { last_screen: local };
            }
            WhiteboardTool::Eraser => {
                let mut erased = false;
                let mut snapshot_pushed = false;
                if let Some(hit_id) = hit_test_element(&self.doc.elements, world_raw, tol_world) {
                    self.push_undo_snapshot();
                    snapshot_pushed = true;
                    self.doc.elements.retain(|e| e.id != hit_id);
                    self.selected_ids.retain(|id| id != &hit_id);
                    erased = true;
                }
                self.interaction = InteractionMode::Erasing {
                    snapshot_pushed,
                    erased_any: erased,
                };
            }
            WhiteboardTool::Select => {
                // 1. Check resize handles of current selection first
                if let Some(sel_bounds) = selection_bounds(&self.doc.elements, &self.selected_ids) {
                    let handle_tol = 10.0 / self.camera.zoom.max(0.2);
                    if let Some(handle) =
                        hit_test_resize_handle(sel_bounds, world_raw, handle_tol)
                    {
                        self.interaction = InteractionMode::ResizingSelection {
                            handle,
                            start_world: world_raw,
                            initial_bounds: sel_bounds,
                            initial_elements: self.doc.elements.clone(),
                            moved: false,
                        };
                        cx.notify();
                        return;
                    }
                }

                // 2. Hit-test top-most element
                if let Some(hit_id) = hit_test_element(&self.doc.elements, world_raw, tol_world) {
                    // Double-click opens inline label editor
                    if event.click_count >= 2 {
                        self.selected_ids = vec![hit_id.clone()];
                        self.sync_style_from_selection();
                        self.start_inline_edit(hit_id, false, window, cx);
                        return;
                    }

                    if event.modifiers.shift {
                        if let Some(pos) = self.selected_ids.iter().position(|id| id == &hit_id) {
                            self.selected_ids.remove(pos);
                        } else {
                            self.selected_ids.push(hit_id);
                        }
                    } else if !self.selected_ids.contains(&hit_id) {
                        self.selected_ids = vec![hit_id];
                    }
                    self.sync_style_from_selection();

                    // Alt/Option-drag duplicates selection before snapshotting drag base
                    let mut undo_pushed = false;
                    if event.modifiers.alt && !self.selected_ids.is_empty() {
                        self.duplicate_selected(Vec2::ZERO, cx);
                        undo_pushed = true;
                    }
                    let initial_elements = self.doc.elements.clone();

                    self.interaction = InteractionMode::DraggingSelection {
                        start_world: world_raw,
                        initial_elements,
                        moved: false,
                        undo_pushed,
                    };
                } else {
                    let additive = event.modifiers.shift;
                    if !additive {
                        self.selected_ids.clear();
                    }
                    self.interaction = InteractionMode::MarqueeSelecting {
                        start_world: world_raw,
                        current_world: world_raw,
                        additive,
                        initial_selected: self.selected_ids.clone(),
                    };
                }
            }
            WhiteboardTool::Text => {
                self.push_undo_snapshot();
                let mut el = WhiteboardElement::new_text(world.x, world.y, "", 18.0);
                el.stroke_color = self.style.stroke_color.clone();
                el.opacity = self.style.opacity;
                let id = el.id.clone();
                self.doc.elements.push(el);
                self.selected_ids = vec![id.clone()];
                if !self.tool_locked {
                    self.tool = WhiteboardTool::Select;
                }
                self.start_inline_edit(id, true, window, cx);
                return;
            }
            WhiteboardTool::Rectangle
            | WhiteboardTool::Diamond
            | WhiteboardTool::Ellipse
            | WhiteboardTool::StickyNote
            | WhiteboardTool::Frame => {
                let kind = match self.tool {
                    WhiteboardTool::Diamond => WhiteboardElementKind::Diamond,
                    WhiteboardTool::Ellipse => WhiteboardElementKind::Ellipse,
                    WhiteboardTool::StickyNote => WhiteboardElementKind::StickyNote,
                    WhiteboardTool::Frame => WhiteboardElementKind::Frame,
                    _ => WhiteboardElementKind::Rectangle,
                };
                let el = self.make_new_element(kind, world);
                self.selected_ids.clear();
                self.interaction = InteractionMode::Creating {
                    element: Box::new(el),
                    origin_world: world,
                    snap_target: None,
                };
            }
            WhiteboardTool::Arrow | WhiteboardTool::Line => {
                let kind = if self.tool == WhiteboardTool::Arrow {
                    WhiteboardElementKind::Arrow
                } else {
                    WhiteboardElementKind::Line
                };
                let snap_dist = 26.0 / self.camera.zoom.max(0.25);
                let start_snap = if kind == WhiteboardElementKind::Arrow {
                    find_snap_target(&self.doc.elements, world_raw, None, snap_dist)
                } else {
                    None
                };
                let start_pt = start_snap.as_ref().map(|(_, p)| *p).unwrap_or(world);
                let mut el = self.make_new_element(kind, start_pt);
                if let Some((target_id, _)) = &start_snap {
                    el.start_binding = Some(ArrowBinding::new(target_id.clone(), 0.0, 5.0));
                }
                self.selected_ids.clear();
                self.interaction = InteractionMode::Creating {
                    element: Box::new(el),
                    origin_world: start_pt,
                    snap_target: start_snap,
                };
            }
            WhiteboardTool::Freedraw => {
                let el = self.make_new_element(WhiteboardElementKind::Freedraw, world_raw);
                self.selected_ids.clear();
                self.interaction = InteractionMode::Creating {
                    element: Box::new(el),
                    origin_world: world_raw,
                    snap_target: None,
                };
            }
        }
        cx.notify();
    }

    fn handle_canvas_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.interaction, InteractionMode::Idle) {
            return;
        }
        let local = self.event_to_local(event.position);
        let world_raw = self.camera.screen_to_world(local);
        let world_snapped = self.snap_world(world_raw);
        let shift = event.modifiers.shift;
        let zoom = self.camera.zoom.max(MIN_CAMERA_ZOOM);
        let grid_snap = self.doc.app_state.snap_to_grid;
        let grid_step = self.grid_step();

        match &mut self.interaction {
            InteractionMode::Idle => {}
            InteractionMode::Panning { last_screen } => {
                let delta = local - *last_screen;
                self.camera.x -= delta.x / zoom;
                self.camera.y -= delta.y / zoom;
                *last_screen = local;
                cx.notify();
            }
            InteractionMode::Creating {
                element,
                origin_world,
                snap_target,
            } => {
                match element.kind {
                    WhiteboardElementKind::Rectangle
                    | WhiteboardElementKind::Diamond
                    | WhiteboardElementKind::Ellipse
                    | WhiteboardElementKind::StickyNote
                    | WhiteboardElementKind::Frame => {
                        let rect = constrain_rect_drag(*origin_world, world_snapped, shift);
                        element.x = rect.x;
                        element.y = rect.y;
                        element.width = rect.width;
                        element.height = rect.height;
                    }
                    WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
                        let snap_dist = 26.0 / zoom.max(0.25);
                        let found = if element.kind == WhiteboardElementKind::Arrow {
                            let exclude = element.start_binding.as_ref().map(|b| b.element_id.as_str());
                            find_snap_target(&self.doc.elements, world_raw, exclude, snap_dist)
                        } else {
                            None
                        };
                        let end_pt = match &found {
                            Some((_, anchor)) => *anchor,
                            None => constrain_line_endpoint(*origin_world, world_snapped, shift),
                        };
                        element.end_binding = found
                            .as_ref()
                            .map(|(id, _)| ArrowBinding::new(id.clone(), 0.0, 5.0));
                        *snap_target = found;
                        let dx = end_pt.x - element.x;
                        let dy = end_pt.y - element.y;
                        element.points = vec![[0.0, 0.0], [dx, dy]];
                        element.sync_bounds_from_points();
                    }
                    WhiteboardElementKind::Freedraw => {
                        let rel = [world_raw.x - element.x, world_raw.y - element.y];
                        let push_it = element.points.last().is_none_or(|last| {
                            let dx = rel[0] - last[0];
                            let dy = rel[1] - last[1];
                            dx * dx + dy * dy >= 4.0
                        });
                        if push_it {
                            element.points.push(rel);
                            element.sync_bounds_from_points();
                        }
                    }
                    WhiteboardElementKind::Text => {}
                }
                cx.notify();
            }
            InteractionMode::DraggingSelection {
                start_world,
                initial_elements,
                moved,
                ..
            } => {
                let raw_delta = world_raw - *start_world;
                let delta = if grid_snap {
                    Vec2::new(
                        snap_value(raw_delta.x, grid_step),
                        snap_value(raw_delta.y, grid_step),
                    )
                } else {
                    raw_delta
                };
                if !*moved && delta.length() > 1.5 {
                    *moved = true;
                }
                if *moved {
                    let selected_set: HashSet<&str> =
                        self.selected_ids.iter().map(String::as_str).collect();
                    let initial_by_id: std::collections::HashMap<&str, &WhiteboardElement> =
                        initial_elements
                            .iter()
                            .map(|e| (e.id.as_str(), e))
                            .collect();
                    for el in &mut self.doc.elements {
                        if !el.is_deleted
                            && selected_set.contains(el.id.as_str())
                            && let Some(orig) = initial_by_id.get(el.id.as_str())
                        {
                            el.x = orig.x + delta.x;
                            el.y = orig.y + delta.y;
                        }
                    }
                    recompute_bound_arrows(&mut self.doc.elements);
                    cx.notify();
                }
            }
            InteractionMode::ResizingSelection {
                handle,
                start_world,
                initial_bounds,
                initial_elements,
                moved,
            } => {
                let delta = world_raw - *start_world;
                if !*moved && delta.length() > 1.0 {
                    *moved = true;
                }
                if *moved {
                    let mut x0 = initial_bounds.min_x();
                    let mut y0 = initial_bounds.min_y();
                    let mut x1 = initial_bounds.max_x();
                    let mut y1 = initial_bounds.max_y();

                    match handle {
                        ResizeHandle::Nw => {
                            x0 += delta.x;
                            y0 += delta.y;
                        }
                        ResizeHandle::N => {
                            y0 += delta.y;
                        }
                        ResizeHandle::Ne => {
                            x1 += delta.x;
                            y0 += delta.y;
                        }
                        ResizeHandle::E => {
                            x1 += delta.x;
                        }
                        ResizeHandle::Se => {
                            x1 += delta.x;
                            y1 += delta.y;
                        }
                        ResizeHandle::S => {
                            y1 += delta.y;
                        }
                        ResizeHandle::Sw => {
                            x0 += delta.x;
                            y1 += delta.y;
                        }
                        ResizeHandle::W => {
                            x0 += delta.x;
                        }
                    }

                    if grid_snap {
                        x0 = snap_value(x0, grid_step);
                        y0 = snap_value(y0, grid_step);
                        x1 = snap_value(x1, grid_step);
                        y1 = snap_value(y1, grid_step);
                    }

                    if x1 - x0 < MIN_SHAPE_SIZE {
                        if matches!(handle, ResizeHandle::Nw | ResizeHandle::W | ResizeHandle::Sw) {
                            x0 = x1 - MIN_SHAPE_SIZE;
                        } else {
                            x1 = x0 + MIN_SHAPE_SIZE;
                        }
                    }
                    if y1 - y0 < MIN_SHAPE_SIZE {
                        if matches!(handle, ResizeHandle::Nw | ResizeHandle::N | ResizeHandle::Ne) {
                            y0 = y1 - MIN_SHAPE_SIZE;
                        } else {
                            y1 = y0 + MIN_SHAPE_SIZE;
                        }
                    }

                    let old_w = initial_bounds.width.max(1.0);
                    let old_h = initial_bounds.height.max(1.0);
                    let new_w = (x1 - x0).max(MIN_SHAPE_SIZE);
                    let new_h = (y1 - y0).max(MIN_SHAPE_SIZE);
                    let sx = new_w / old_w;
                    let sy = new_h / old_h;

                    let selected_set: HashSet<&str> =
                        self.selected_ids.iter().map(String::as_str).collect();
                    let initial_by_id: std::collections::HashMap<&str, &WhiteboardElement> =
                        initial_elements
                            .iter()
                            .map(|e| (e.id.as_str(), e))
                            .collect();

                    for el in &mut self.doc.elements {
                        if !el.is_deleted
                            && selected_set.contains(el.id.as_str())
                            && let Some(orig) = initial_by_id.get(el.id.as_str())
                        {
                            if orig.kind.is_linear() && !orig.points.is_empty() {
                                let scaled_world: Vec<Vec2> = orig
                                    .world_points()
                                    .into_iter()
                                    .map(|p| {
                                        Vec2::new(
                                            x0 + (p.x - initial_bounds.min_x()) * sx,
                                            y0 + (p.y - initial_bounds.min_y()) * sy,
                                        )
                                    })
                                    .collect();
                                let first = scaled_world[0];
                                el.x = first.x;
                                el.y = first.y;
                                el.points = scaled_world
                                    .into_iter()
                                    .map(|p| [p.x - first.x, p.y - first.y])
                                    .collect();
                                el.sync_bounds_from_points();
                            } else {
                                let ob = orig.world_bounds();
                                el.x = x0 + (ob.min_x() - initial_bounds.min_x()) * sx;
                                el.y = y0 + (ob.min_y() - initial_bounds.min_y()) * sy;
                                el.width = (ob.width * sx).max(MIN_SHAPE_SIZE);
                                el.height = (ob.height * sy).max(MIN_SHAPE_SIZE);
                            }
                        }
                    }
                    recompute_bound_arrows(&mut self.doc.elements);
                    cx.notify();
                }
            }
            InteractionMode::MarqueeSelecting {
                start_world,
                current_world,
                additive,
                initial_selected,
            } => {
                *current_world = world_raw;
                let rect = WorldRect::from_min_max(
                    start_world.x,
                    start_world.y,
                    current_world.x,
                    current_world.y,
                );
                let hits = elements_in_marquee(&self.doc.elements, rect);
                if *additive {
                    let mut merged = initial_selected.clone();
                    for id in hits {
                        if !merged.contains(&id) {
                            merged.push(id);
                        }
                    }
                    self.selected_ids = merged;
                } else {
                    self.selected_ids = hits;
                }
                cx.notify();
            }
            InteractionMode::Erasing {
                snapshot_pushed,
                erased_any,
            } => {
                let tol_world = 10.0 / zoom.max(0.2);
                if let Some(hit_id) = hit_test_element(&self.doc.elements, world_raw, tol_world) {
                    if !*snapshot_pushed {
                        self.history.push(self.doc.elements.clone());
                        *snapshot_pushed = true;
                    }
                    self.doc.elements.retain(|e| e.id != hit_id);
                    self.selected_ids.retain(|id| id != &hit_id);
                    *erased_any = true;
                    cx.notify();
                }
            }
        }
    }

    fn handle_canvas_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = std::mem::replace(&mut self.interaction, InteractionMode::Idle);
        match mode {
            InteractionMode::Idle | InteractionMode::Panning { .. } => {}
            InteractionMode::Creating { mut element, .. } => {
                let mut valid = true;
                match element.kind {
                    WhiteboardElementKind::Rectangle
                    | WhiteboardElementKind::Diamond
                    | WhiteboardElementKind::Ellipse => {
                        if element.width < 8.0 && element.height < 8.0 {
                            element.width = DEFAULT_CLICK_SHAPE_W;
                            element.height = DEFAULT_CLICK_SHAPE_H;
                            element.x -= DEFAULT_CLICK_SHAPE_W * 0.5;
                            element.y -= DEFAULT_CLICK_SHAPE_H * 0.5;
                        }
                    }
                    WhiteboardElementKind::StickyNote => {
                        if element.width < 12.0 && element.height < 12.0 {
                            element.width = DEFAULT_STICKY_W;
                            element.height = DEFAULT_STICKY_H;
                            element.x -= DEFAULT_STICKY_W * 0.5;
                            element.y -= DEFAULT_STICKY_H * 0.5;
                        }
                    }
                    WhiteboardElementKind::Frame => {
                        if element.width < 16.0 && element.height < 16.0 {
                            element.width = DEFAULT_FRAME_W;
                            element.height = DEFAULT_FRAME_H;
                        }
                    }
                    WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
                        let pts = element.world_points();
                        if pts.len() < 2 || pts[0].distance_to(pts[pts.len() - 1]) < 4.0 {
                            valid = false;
                        }
                    }
                    WhiteboardElementKind::Freedraw => {
                        element.points = simplify_freedraw_points(&element.points, 2.0);
                        element.sync_bounds_from_points();
                        if element.points.len() < 2 {
                            valid = false;
                        }
                    }
                    WhiteboardElementKind::Text => {}
                }

                if valid {
                    let element = *element;
                    self.push_undo_snapshot();
                    let new_id = element.id.clone();
                    let is_frame = element.kind == WhiteboardElementKind::Frame;
                    if is_frame {
                        // Place frames behind other elements
                        self.doc.elements.insert(0, element);
                    } else {
                        self.doc.elements.push(element);
                    }
                    recompute_bound_arrows(&mut self.doc.elements);
                    self.selected_ids = vec![new_id];
                    self.sync_style_from_selection();
                    self.schedule_autosave(cx);
                    if !self.tool_locked && self.tool != WhiteboardTool::Freedraw {
                        self.tool = WhiteboardTool::Select;
                    }
                }
            }
            InteractionMode::DraggingSelection {
                initial_elements,
                moved,
                undo_pushed,
                ..
            } => {
                if moved {
                    if !undo_pushed {
                        self.history.push(initial_elements);
                    }
                    self.schedule_autosave(cx);
                }
            }
            InteractionMode::ResizingSelection {
                initial_elements,
                moved,
                ..
            } => {
                if moved {
                    self.history.push(initial_elements);
                    self.schedule_autosave(cx);
                }
            }
            InteractionMode::MarqueeSelecting { .. } => {
                self.sync_style_from_selection();
            }
            InteractionMode::Erasing { erased_any, .. } => {
                if erased_any {
                    self.schedule_autosave(cx);
                }
            }
        }
        cx.notify();
    }

    fn handle_canvas_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(delta) => (f64::from(delta.x) * 28.0, f64::from(delta.y) * 28.0),
            ScrollDelta::Pixels(delta) => (
                f64::from(f32::from(delta.x)),
                f64::from(f32::from(delta.y)),
            ),
        };
        if event.modifiers.platform || event.modifiers.control {
            let local = self.event_to_local(event.position);
            let factor = (1.0 + dy * 0.0045).clamp(0.75, 1.35);
            self.zoom_by_factor(factor, local, cx);
        } else {
            let z = self.camera.zoom.max(MIN_CAMERA_ZOOM);
            self.camera.x -= dx / z;
            self.camera.y -= dy / z;
            cx.notify();
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Don't hijack typing while inline text editor or input popovers are active
        if self.editing_element_id.is_some()
            || self.pi_diagram_popup.is_open()
            || self.board_menu_popup.is_open()
        {
            if event.keystroke.key == "escape" {
                if self.editing_element_id.is_some() {
                    self.cancel_inline_edit(window, cx);
                } else {
                    self.close_all_popovers(cx);
                    window.focus(&self.focus_handle, cx);
                }
                cx.stop_propagation();
            }
            return;
        }

        let ks = &event.keystroke;
        let cmd = ks.modifiers.platform || ks.modifiers.control;
        let shift = ks.modifiers.shift;
        let key = ks.key.as_str();

        if key == "space" && !cmd {
            self.space_held = true;
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if cmd {
            match key {
                "s" if !shift => {
                    self.save_now(true, cx);
                    cx.stop_propagation();
                    return;
                }
                "z" if shift => {
                    self.redo(cx);
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    self.undo(cx);
                    cx.stop_propagation();
                    return;
                }
                "d" => {
                    self.duplicate_selected(Vec2::new(24.0, 24.0), cx);
                    cx.stop_propagation();
                    return;
                }
                "a" => {
                    self.select_all(cx);
                    cx.stop_propagation();
                    return;
                }
                "=" | "+" => {
                    self.zoom_by_factor(1.2, self.viewport_center_screen(), cx);
                    cx.stop_propagation();
                    return;
                }
                "-" => {
                    self.zoom_by_factor(1.0 / 1.2, self.viewport_center_screen(), cx);
                    cx.stop_propagation();
                    return;
                }
                "0" => {
                    self.reset_zoom(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
            return;
        }

        match key {
            "escape" => {
                if !self.close_all_popovers(cx) {
                    if !matches!(self.interaction, InteractionMode::Idle) {
                        self.interaction = InteractionMode::Idle;
                    } else if !self.selected_ids.is_empty() {
                        self.selected_ids.clear();
                    } else {
                        self.tool = WhiteboardTool::Select;
                    }
                    cx.notify();
                }
                cx.stop_propagation();
            }
            "backspace" | "delete" => {
                self.delete_selected(cx);
                cx.stop_propagation();
            }
            "enter" => {
                if self.selected_ids.len() == 1 {
                    let id = self.selected_ids[0].clone();
                    self.start_inline_edit(id, false, window, cx);
                    cx.stop_propagation();
                }
            }
            "up" => {
                let step = if shift { 10.0 } else { 1.0 };
                self.nudge_selected(Vec2::new(0.0, -step), cx);
                cx.stop_propagation();
            }
            "down" => {
                let step = if shift { 10.0 } else { 1.0 };
                self.nudge_selected(Vec2::new(0.0, step), cx);
                cx.stop_propagation();
            }
            "left" => {
                let step = if shift { 10.0 } else { 1.0 };
                self.nudge_selected(Vec2::new(-step, 0.0), cx);
                cx.stop_propagation();
            }
            "right" => {
                let step = if shift { 10.0 } else { 1.0 };
                self.nudge_selected(Vec2::new(step, 0.0), cx);
                cx.stop_propagation();
            }
            "[" => {
                let action = if shift {
                    LayerAction::SendToBack
                } else {
                    LayerAction::SendBackward
                };
                self.apply_layer_action(action, cx);
                cx.stop_propagation();
            }
            "]" => {
                let action = if shift {
                    LayerAction::BringToFront
                } else {
                    LayerAction::BringForward
                };
                self.apply_layer_action(action, cx);
                cx.stop_propagation();
            }
            "1" | "!" if shift => {
                self.fit_all_elements(cx);
                cx.stop_propagation();
            }
            "q" if !shift => {
                self.toggle_tool_lock(cx);
                cx.stop_propagation();
            }
            other if !shift => {
                if let Some(tool) = WhiteboardTool::from_key(other) {
                    self.tool = tool;
                    cx.notify();
                    cx.stop_propagation();
                }
            }
            _ => {}
        }
    }

    fn handle_key_up(
        &mut self,
        event: &KeyUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space" && self.space_held {
            self.space_held = false;
            cx.notify();
        }
    }

    fn active_cursor(&self) -> CursorStyle {
        if matches!(self.interaction, InteractionMode::Panning { .. }) {
            return CursorStyle::ClosedHand;
        }
        if self.space_held || self.tool == WhiteboardTool::Hand {
            return CursorStyle::OpenHand;
        }
        match self.tool {
            WhiteboardTool::Select => CursorStyle::Arrow,
            WhiteboardTool::Text => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        }
    }
}

// ============================================================================
// 120fps GPUI Vector Canvas Painting
// ============================================================================

#[derive(Clone)]
struct CanvasRenderSnapshot {
    elements: Vec<WhiteboardElement>,
    preview_element: Option<WhiteboardElement>,
    snap_target: Option<(String, Vec2)>,
    marquee: Option<WorldRect>,
    selected_ids: Vec<String>,
    editing_id: Option<String>,
    camera: Camera2D,
    show_grid: bool,
    grid_size: u32,
    dark_mode: bool,
    canvas_bg: Hsla,
    grid_dot_color: Hsla,
    ink_text: Hsla,
    accent: Hsla,
    surface_overlay: Hsla,
    font_sans: SharedString,
}

fn paint_path_cmds(
    cmds: &[PathCmd],
    to_px: &impl Fn(Vec2) -> Point<Pixels>,
    color: Hsla,
    stroke_width: Option<f32>,
    stroke_style: StrokeStyle,
    zoom: f32,
    window: &mut Window,
) {
    if cmds.is_empty() || color.a <= 0.001 {
        return;
    }

    let mut builder = match stroke_width {
        Some(width) => {
            let w = width.max(0.75);
            let mut b = PathBuilder::stroke(px(w)).with_style(PathStyle::Stroke(StrokeOptions {
                line_width: w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            }));
            match stroke_style {
                StrokeStyle::Solid => {}
                StrokeStyle::Dashed => {
                    let dash = (10.0 * zoom).clamp(4.0, 28.0);
                    let gap = (6.0 * zoom).clamp(3.0, 18.0);
                    b = b.dash_array(&[px(dash), px(gap)]);
                }
                StrokeStyle::Dotted => {
                    let dot = (w * 0.85).clamp(1.2, 6.0);
                    let gap = (5.5 * zoom).clamp(3.0, 14.0);
                    b = b.dash_array(&[px(dot), px(gap)]);
                }
            }
            b
        }
        None => PathBuilder::fill(),
    };

    let mut has_subpath = false;
    for cmd in cmds {
        match *cmd {
            PathCmd::MoveTo(p) => {
                builder.move_to(to_px(p));
                has_subpath = true;
            }
            PathCmd::LineTo(p) => {
                if has_subpath {
                    builder.line_to(to_px(p));
                } else {
                    builder.move_to(to_px(p));
                    has_subpath = true;
                }
            }
            PathCmd::CubicTo { ctrl1, ctrl2, to } => {
                if has_subpath {
                    // Verified in bezel-gpui 0.3.34 path_builder.rs:185: (to, control_a, control_b)
                    builder.cubic_bezier_to(to_px(to), to_px(ctrl1), to_px(ctrl2));
                } else {
                    builder.move_to(to_px(to));
                    has_subpath = true;
                }
            }
            PathCmd::Close => {
                if has_subpath {
                    builder.close();
                }
            }
        }
    }

    if !has_subpath {
        return;
    }

    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_shaped_lines(
    lines: &[String],
    anchor_x: f32,
    start_y: f32,
    centered_x: bool,
    font_size_px: f32,
    weight: FontWeight,
    color: Hsla,
    font_family: &SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    if font_size_px < 4.5 || color.a <= 0.001 {
        return;
    }
    let line_height = (font_size_px * 1.28).max(font_size_px + 2.0);
    let font = Font {
        family: font_family.clone(),
        features: FontFeatures::default(),
        fallbacks: None,
        weight,
        style: FontStyle::Normal,
    };

    for (idx, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let text = SharedString::from(line.clone());
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(text, px(font_size_px), &[run], None);
        let draw_x = if centered_x {
            anchor_x - f32::from(shaped.width) * 0.5
        } else {
            anchor_x
        };
        let draw_y = start_y + idx as f32 * line_height;
        let _ = shaped.paint(
            point(px(draw_x), px(draw_y)),
            px(line_height),
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }
}

fn paint_single_element(
    el: &WhiteboardElement,
    snap: &CanvasRenderSnapshot,
    to_px: &impl Fn(Vec2) -> Point<Pixels>,
    is_editing: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let opacity = (f32::from(el.opacity.min(100)) / 100.0).clamp(0.0, 1.0);
    if opacity <= 0.01 {
        return;
    }

    let zoom = snap.camera.zoom as f32;
    let stroke_color = adapt_stroke_color(&el.stroke_color, snap.dark_mode, snap.ink_text)
        .opacity(opacity);
    let stroke_w = ((el.stroke_width as f32) * zoom).clamp(0.8, 24.0);
    let b = el.world_bounds();

    // 1. StickyNote drop shadow + top accent pin bar
    if el.kind == WhiteboardElementKind::StickyNote {
        let tl = to_px(Vec2::new(b.min_x(), b.min_y()));
        let br = to_px(Vec2::new(b.max_x(), b.max_y()));
        let w_px = (br.x - tl.x).max(px(1.0));
        let h_px = (br.y - tl.y).max(px(1.0));
        let radius = px((6.0 * zoom).clamp(2.0, 14.0));
        let shadow_off = px((3.5 * zoom).clamp(1.5, 8.0));
        let shadow_color = Hsla::black().opacity(if snap.dark_mode { 0.36 } else { 0.14 } * opacity);
        window.paint_quad(
            fill(
                Bounds::new(
                    point(tl.x + shadow_off * 0.4, tl.y + shadow_off),
                    size(w_px, h_px),
                ),
                shadow_color,
            )
            .corner_radii(radius),
        );
    }

    // 2. Interior fill
    if let Some(fill_color) =
        adapt_fill_color(&el.background_color, el.fill_style, el.kind, snap.dark_mode)
    {
        let fill_color = fill_color.opacity(opacity);
        match el.fill_style {
            FillStyle::Solid => {
                let fill_cmds = match el.kind {
                    WhiteboardElementKind::Rectangle | WhiteboardElementKind::StickyNote => {
                        rough_rectangle(b.x, b.y, b.width, b.height, el.roundness, 0, el.seed)
                    }
                    WhiteboardElementKind::Diamond => {
                        rough_diamond(b.x, b.y, b.width, b.height, 0, el.seed)
                    }
                    WhiteboardElementKind::Ellipse => rough_ellipse(
                        b.center().x,
                        b.center().y,
                        b.width * 0.5,
                        b.height * 0.5,
                        0,
                        el.seed,
                    ),
                    _ => Vec::new(),
                };
                paint_path_cmds(
                    &fill_cmds,
                    to_px,
                    fill_color,
                    None,
                    StrokeStyle::Solid,
                    zoom,
                    window,
                );
            }
            FillStyle::Hachure | FillStyle::CrossHatch => {
                if let Some(poly) = shape_fill_polygon_world(el) {
                    let cross = el.fill_style == FillStyle::CrossHatch;
                    let gap = (el.stroke_width * 4.5).max(8.5);
                    let cmds =
                        hachure_fill_polygon(&poly, -41.0, gap, cross, el.roughness, el.seed);
                    paint_path_cmds(
                        &cmds,
                        to_px,
                        fill_color,
                        Some((stroke_w * 0.65).max(0.8)),
                        StrokeStyle::Solid,
                        zoom,
                        window,
                    );
                }
            }
            FillStyle::None => {}
        }
    }

    // StickyNote subtle top accent pin bar
    if el.kind == WhiteboardElementKind::StickyNote {
        let tl = to_px(Vec2::new(b.min_x(), b.min_y()));
        let br = to_px(Vec2::new(b.max_x(), b.max_y()));
        let w_px = (br.x - tl.x).max(px(1.0));
        let bar_h = px((4.0 * zoom).clamp(1.5, 8.0));
        window.paint_quad(fill(
            Bounds::new(point(tl.x + px(4.0 * zoom), tl.y + px(1.0)), size((w_px - px(8.0 * zoom)).max(px(1.0)), bar_h)),
            stroke_color.opacity(0.45),
        ));
    }

    // 3. Primary outline / stroke
    match el.kind {
        WhiteboardElementKind::Rectangle
        | WhiteboardElementKind::StickyNote
        | WhiteboardElementKind::Frame => {
            let outline_cmds = rough_rectangle(
                b.x,
                b.y,
                b.width,
                b.height,
                el.roundness,
                el.roughness,
                el.seed,
            );
            paint_path_cmds(
                &outline_cmds,
                to_px,
                stroke_color,
                Some(stroke_w),
                el.stroke_style,
                zoom,
                window,
            );
        }
        WhiteboardElementKind::Diamond => {
            let outline_cmds =
                rough_diamond(b.x, b.y, b.width, b.height, el.roughness, el.seed);
            paint_path_cmds(
                &outline_cmds,
                to_px,
                stroke_color,
                Some(stroke_w),
                el.stroke_style,
                zoom,
                window,
            );
        }
        WhiteboardElementKind::Ellipse => {
            let c = b.center();
            let outline_cmds =
                rough_ellipse(c.x, c.y, b.width * 0.5, b.height * 0.5, el.roughness, el.seed);
            paint_path_cmds(
                &outline_cmds,
                to_px,
                stroke_color,
                Some(stroke_w),
                el.stroke_style,
                zoom,
                window,
            );
        }
        WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
            let pts = el.world_points();
            if pts.len() >= 2 {
                let body = rough_polyline(&pts, el.roughness, el.seed);
                paint_path_cmds(
                    &body,
                    to_px,
                    stroke_color,
                    Some(stroke_w),
                    el.stroke_style,
                    zoom,
                    window,
                );
                let head_size = (el.stroke_width * 5.5).max(11.0);
                let (start_head, start_filled) =
                    arrowhead_paths(pts[0], pts[1], el.start_arrowhead, head_size);
                if !start_head.is_empty() {
                    if start_filled {
                        paint_path_cmds(
                            &start_head,
                            to_px,
                            stroke_color,
                            None,
                            StrokeStyle::Solid,
                            zoom,
                            window,
                        );
                    }
                    paint_path_cmds(
                        &start_head,
                        to_px,
                        stroke_color,
                        Some(stroke_w),
                        StrokeStyle::Solid,
                        zoom,
                        window,
                    );
                }
                let last = pts.len() - 1;
                let (end_head, end_filled) =
                    arrowhead_paths(pts[last], pts[last - 1], el.end_arrowhead, head_size);
                if !end_head.is_empty() {
                    if end_filled {
                        paint_path_cmds(
                            &end_head,
                            to_px,
                            stroke_color,
                            None,
                            StrokeStyle::Solid,
                            zoom,
                            window,
                        );
                    }
                    paint_path_cmds(
                        &end_head,
                        to_px,
                        stroke_color,
                        Some(stroke_w),
                        StrokeStyle::Solid,
                        zoom,
                        window,
                    );
                }
            }
        }
        WhiteboardElementKind::Freedraw => {
            let pts = el.world_points();
            if pts.len() >= 2 {
                let body = rough_polyline(&pts, 0, el.seed);
                paint_path_cmds(
                    &body,
                    to_px,
                    stroke_color,
                    Some(stroke_w),
                    StrokeStyle::Solid,
                    zoom,
                    window,
                );
            }
        }
        WhiteboardElementKind::Text => {}
    }

    // 4. Text label (skip while actively editing inline)
    if is_editing {
        return;
    }
    let Some(raw_text) = el.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) else {
        return;
    };

    let scaled_font = ((el.font_size as f32) * zoom).clamp(4.0, 128.0);
    if scaled_font < 4.5 {
        return;
    }

    let text_color = if el.kind == WhiteboardElementKind::StickyNote {
        parse_hex_color("#1e1e1e")
            .unwrap_or(Hsla::black())
            .opacity(opacity)
    } else {
        stroke_color
    };

    match el.kind {
        WhiteboardElementKind::Frame => {
            let title_font = scaled_font.clamp(9.0, 22.0);
            let tl = to_px(Vec2::new(b.min_x(), b.min_y()));
            let pill_h = (title_font * 1.55).max(16.0);
            let pill_w = (raw_text.chars().count() as f32 * title_font * 0.58 + 14.0).max(40.0);
            let pill_y = f32::from(tl.y) - pill_h - 4.0;
            window.paint_quad(
                quad(
                    Bounds::new(point(tl.x, px(pill_y)), size(px(pill_w), px(pill_h))),
                    Corners::all(px(4.0)),
                    snap.surface_overlay.opacity(0.92),
                    Edges::all(px(1.0)),
                    stroke_color.opacity(0.45),
                    BorderStyle::Solid,
                ),
            );
            paint_shaped_lines(
                &[raw_text.to_string()],
                f32::from(tl.x) + 7.0,
                pill_y + (pill_h - title_font * 1.25) * 0.5,
                false,
                title_font,
                FontWeight::SEMIBOLD,
                snap.ink_text.opacity(0.9 * opacity),
                &snap.font_sans,
                window,
                cx,
            );
        }
        WhiteboardElementKind::Text => {
            let tl = to_px(Vec2::new(b.min_x(), b.min_y()));
            let lines: Vec<String> = raw_text.lines().map(str::to_string).collect();
            paint_shaped_lines(
                &lines,
                f32::from(tl.x),
                f32::from(tl.y),
                false,
                scaled_font,
                FontWeight::MEDIUM,
                text_color,
                &snap.font_sans,
                window,
                cx,
            );
        }
        WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
            let pts = el.world_points();
            let mid_world = if pts.len() >= 2 {
                let m = pts.len() / 2;
                pts[m - 1].lerp(pts[m], 0.5)
            } else {
                b.center()
            };
            let mid_px = to_px(mid_world);
            let pill_h = (scaled_font * 1.48).max(15.0);
            let pill_w = (raw_text.chars().count() as f32 * scaled_font * 0.56 + 12.0).max(28.0);
            window.paint_quad(
                fill(
                    Bounds::new(
                        point(mid_px.x - px(pill_w * 0.5), mid_px.y - px(pill_h * 0.5)),
                        size(px(pill_w), px(pill_h)),
                    ),
                    snap.canvas_bg.opacity(0.94),
                )
                .corner_radii(px(4.0)),
            );
            paint_shaped_lines(
                &[raw_text.to_string()],
                f32::from(mid_px.x),
                f32::from(mid_px.y) - scaled_font * 0.64,
                true,
                scaled_font,
                FontWeight::MEDIUM,
                text_color,
                &snap.font_sans,
                window,
                cx,
            );
        }
        WhiteboardElementKind::StickyNote => {
            let usable_w = (b.width - 24.0).max(40.0);
            let chars_per_line = (usable_w / (el.font_size * 0.56)).floor().max(8.0) as usize;
            let lines = wrap_text_lines(raw_text, chars_per_line);
            let line_h = scaled_font * 1.28;
            let total_h = lines.len() as f32 * line_h;
            let c_px = to_px(b.center());
            let start_y = f32::from(c_px.y) - total_h * 0.5;
            paint_shaped_lines(
                &lines,
                f32::from(c_px.x),
                start_y,
                true,
                scaled_font,
                FontWeight::MEDIUM,
                text_color,
                &snap.font_sans,
                window,
                cx,
            );
        }
        _ => {
            let usable_w = (b.width - 20.0).max(44.0);
            let chars_per_line = (usable_w / (el.font_size * 0.56)).floor().max(8.0) as usize;
            let lines = wrap_text_lines(raw_text, chars_per_line);
            let line_h = scaled_font * 1.28;
            let total_h = lines.len() as f32 * line_h;
            let c_px = to_px(b.center());
            let start_y = f32::from(c_px.y) - total_h * 0.5;
            paint_shaped_lines(
                &lines,
                f32::from(c_px.x),
                start_y,
                true,
                scaled_font,
                FontWeight::MEDIUM,
                text_color,
                &snap.font_sans,
                window,
                cx,
            );
        }
    }
}

fn paint_whiteboard_canvas(
    bounds: Bounds<Pixels>,
    snap: &CanvasRenderSnapshot,
    window: &mut Window,
    cx: &mut App,
) {
    let ox = f64::from(f32::from(bounds.origin.x));
    let oy = f64::from(f32::from(bounds.origin.y));
    let vw = f64::from(f32::from(bounds.size.width)).max(1.0);
    let vh = f64::from(f32::from(bounds.size.height)).max(1.0);

    let to_px = |w: Vec2| -> Point<Pixels> {
        let s = snap.camera.world_to_screen(w);
        point(px((ox + s.x) as f32), px((oy + s.y) as f32))
    };

    window.with_content_mask(Some(ContentMask::new(bounds)), |window| {
        // 1. Canvas background
        window.paint_quad(fill(bounds, snap.canvas_bg));

        let visible = snap.camera.visible_world_rect(vw, vh).expanded(120.0);

        // 2. Adaptive procedural dot grid
        if snap.show_grid {
            let mut step = f64::from(snap.grid_size.max(8));
            while step * snap.camera.zoom < 16.0 {
                step *= 2.0;
            }
            while step * snap.camera.zoom > 56.0 && step > 10.0 {
                step *= 0.5;
            }
            let start_x = (visible.min_x() / step).floor() * step;
            let start_y = (visible.min_y() / step).floor() * step;
            let dot_sz = ((1.75 * snap.camera.zoom as f32).clamp(1.25, 2.5)).round();
            let half_dot = dot_sz * 0.5;

            let mut painted = 0usize;
            let mut wy = start_y;
            while wy <= visible.max_y() && painted < 5500 {
                let mut wx = start_x;
                while wx <= visible.max_x() && painted < 5500 {
                    let pt = to_px(Vec2::new(wx, wy));
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(pt.x - px(half_dot), pt.y - px(half_dot)),
                                size(px(dot_sz), px(dot_sz)),
                            ),
                            snap.grid_dot_color,
                        )
                        .corner_radii(px(half_dot)),
                    );
                    wx += step;
                    painted += 1;
                }
                wy += step;
            }
        }

        // 3. Elements (viewport-culled)
        for el in &snap.elements {
            if el.is_deleted {
                continue;
            }
            if !el.world_bounds().expanded(32.0).intersects(visible) {
                continue;
            }
            let is_editing = snap.editing_id.as_deref() == Some(el.id.as_str());
            paint_single_element(el, snap, &to_px, is_editing, window, cx);
        }

        // 4. Live element creation preview
        if let Some(preview) = &snap.preview_element {
            paint_single_element(preview, snap, &to_px, false, window, cx);
        }

        // 5. Snap target highlight ring & anchor dot
        if let Some((target_id, anchor_pt)) = &snap.snap_target {
            if let Some(target_el) = snap
                .elements
                .iter()
                .find(|e| !e.is_deleted && &e.id == target_id)
            {
                let tb = target_el.world_bounds().expanded(5.0);
                let tl = to_px(Vec2::new(tb.min_x(), tb.min_y()));
                let br = to_px(Vec2::new(tb.max_x(), tb.max_y()));
                window.paint_quad(
                    quad(
                        Bounds::new(tl, size(br.x - tl.x, br.y - tl.y)),
                        Corners::all(px(6.0)),
                        snap.accent.opacity(0.08),
                        Edges::all(px(2.0)),
                        snap.accent.opacity(0.85),
                        BorderStyle::Solid,
                    ),
                );
            }
            let ap = to_px(*anchor_pt);
            window.paint_quad(
                quad(
                    Bounds::new(point(ap.x - px(5.0), ap.y - px(5.0)), size(px(10.0), px(10.0))),
                    Corners::all(px(5.0)),
                    snap.accent,
                    Edges::all(px(2.0)),
                    Hsla::white(),
                    BorderStyle::Solid,
                ),
            );
        }

        // 6. Selection bounding box & 8 resize handles
        if let Some(sel_bounds) = selection_bounds(&snap.elements, &snap.selected_ids) {
            let pad = 6.0 / snap.camera.zoom.max(0.25);
            let padded = sel_bounds.expanded(pad);
            let tl = to_px(Vec2::new(padded.min_x(), padded.min_y()));
            let br = to_px(Vec2::new(padded.max_x(), padded.max_y()));
            window.paint_quad(outline(
                Bounds::new(tl, size((br.x - tl.x).max(px(1.0)), (br.y - tl.y).max(px(1.0)))),
                snap.accent,
                BorderStyle::Solid,
            ));

            for (_, pos) in resize_handle_positions(sel_bounds) {
                let hp = to_px(pos);
                let h_size = px(8.0);
                let h_half = px(4.0);
                window.paint_quad(
                    quad(
                        Bounds::new(point(hp.x - h_half, hp.y - h_half), size(h_size, h_size)),
                        Corners::all(px(2.0)),
                        if snap.dark_mode {
                            snap.surface_overlay
                        } else {
                            Hsla::white()
                        },
                        Edges::all(px(1.5)),
                        snap.accent,
                        BorderStyle::Solid,
                    ),
                );
            }
        }

        // 7. Marquee selection box
        if let Some(m) = snap.marquee {
            let tl = to_px(Vec2::new(m.min_x(), m.min_y()));
            let br = to_px(Vec2::new(m.max_x(), m.max_y()));
            window.paint_quad(
                quad(
                    Bounds::new(tl, size((br.x - tl.x).max(px(1.0)), (br.y - tl.y).max(px(1.0)))),
                    Corners::all(px(2.0)),
                    snap.accent.opacity(0.12),
                    Edges::all(px(1.0)),
                    snap.accent.opacity(0.85),
                    BorderStyle::Solid,
                ),
            );
        }
    });
}

// ============================================================================
// Floating Excalidraw-Inspired Bezel Chrome UI
// ============================================================================

impl WhiteboardView {
    fn floating_pill(&self, bt: &BezelTheme) -> gpui::Div {
        div()
            .occlude()
            .bg(bt.surface_raised)
            .border_1()
            .border_color(bt.border)
            .rounded(px(10.0))
            .shadow(frame_shadows())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    fn render_top_left_board_bar(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let dark_mode = bt.appearance.is_dark();
        let hover_bg = bt.element_hover;
        let board_trigger = popover::trigger_press(
            div()
                .id("wb-board-menu-trigger")
                .relative()
                .h(px(30.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.board_menu_popup.take_press_was_open() {
                        popover::close_popup(this, cx, |v| &mut v.board_menu_popup);
                    } else {
                        popover::close_popup(this, cx, |v| &mut v.pi_diagram_popup);
                        popover::close_popup(this, cx, |v| &mut v.help_popup);
                        this.refresh_board_list(cx);
                        this.board_menu_popup.open(());
                    }
                    cx.notify();
                }))
                .child(
                    bicons::icon(glyph::Layers)
                        .size(px(13.5))
                        .text_color(bt.text_muted),
                )
                .child(
                    div()
                        .max_w(px(148.0))
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(self.board_title.clone()),
                )
                .when(self.dirty || self.saving, |el| {
                    el.child(status_dot(if self.saving {
                        bt.accent
                    } else {
                        bt.warning
                    }))
                })
                .child(
                    bicons::icon(glyph::ChevronDown)
                        .size(px(12.0))
                        .text_color(bt.text_faint),
                )
                .when(self.board_menu_popup.get().is_some(), |el| {
                    el.child(self.render_board_menu_popover(bt, cx))
                }),
            |v| &mut v.board_menu_popup,
            cx,
        );

        self.floating_pill(bt)
            .p(px(3.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(board_trigger)
            .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(bt.border_faint))
            .child(
                div()
                    .id("wb-save-btn")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| Tooltip::text("Save board (⌘S)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_now(true, cx);
                    }))
                    .child(
                        bicons::icon(glyph::Save)
                            .size(px(14.0))
                            .text_color(if self.dirty { bt.accent } else { bt.text_muted }),
                    ),
            )
            .child(
                div()
                    .id("wb-export-svg-btn")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|window, cx| {
                        Tooltip::text("Export SVG & copy to clipboard", window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.export_svg(dark_mode, cx);
                    }))
                    .child(
                        bicons::icon(glyph::Download)
                            .size(px(14.0))
                            .text_color(bt.text_muted),
                    ),
            )
            .into_any_element()
    }

    fn render_board_menu_popover(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.element_hover;
        let current_file = self.current_file.clone();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id("wb-board-menu-card")
                .w(px(276.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(popover::menu_heading(bt, "Workspace Boards"))
                .when(self.boards.is_empty(), |el| {
                    el.child(popover::menu_note(
                        bt,
                        "No saved .excalidraw files yet. Save or create one below.",
                    ))
                })
                .children(self.boards.iter().enumerate().map(|(idx, board)| {
                    let is_active = current_file.as_ref() == Some(&board.path);
                    let open_path = board.path.clone();
                    let del_path = board.path.clone();
                    popover::menu_row(bt, is_active, None)
                        .id(SharedString::from(format!("wb-board-row-{idx}")))
                        .when(!is_active, |el| el.hover(move |s| s.bg(hover_bg)))
                        .justify_between()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_board(open_path.clone(), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.0))
                                        .font_weight(if is_active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(bt.text)
                                        .child(board.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(bt.text_faint)
                                        .child(format!("{} elements", board.element_count)),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("wb-board-del-{idx}")))
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_board(del_path.clone(), cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    bicons::icon(glyph::Trash)
                                        .size(px(11.5))
                                        .text_color(bt.text_faint),
                                ),
                        )
                }))
                .child(popover::divider(bt))
                .child(popover::menu_heading(bt, "New Board from Template"))
                .child(
                    div()
                        .px(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(bt.input_bg)
                                .border_1()
                                .border_color(bt.border)
                                .flex()
                                .items_center()
                                .child(self.new_board_title_input.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(4.0))
                                .children(WhiteboardTemplate::ALL.iter().enumerate().map(
                                    |(idx, &tpl)| {
                                        let active = self.new_board_template == tpl;
                                        div()
                                            .id(SharedString::from(format!("wb-tpl-{idx}")))
                                            .px(px(7.0))
                                            .py(px(3.5))
                                            .rounded(px(6.0))
                                            .text_size(px(10.5))
                                            .cursor_pointer()
                                            .bg(if active {
                                                bt.accent.opacity(0.16)
                                            } else {
                                                bt.surface
                                            })
                                            .border_1()
                                            .border_color(if active {
                                                bt.accent
                                            } else {
                                                bt.border_faint
                                            })
                                            .text_color(if active {
                                                bt.accent
                                            } else {
                                                bt.text_muted
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.new_board_template = tpl;
                                                cx.notify();
                                            }))
                                            .child(tpl.label())
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id("wb-create-board-btn")
                                .h(px(28.0))
                                .rounded(px(6.0))
                                .bg(bt.accent_strong)
                                .text_color(bt.on_accent)
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.create_new_board(cx);
                                }))
                                .child(bicons::icon(glyph::Plus).size(px(12.5)).text_color(bt.on_accent))
                                .child("Create Board"),
                        ),
                )
                .when_some(current_file, |el, path| {
                    el.child(popover::divider(bt)).child(
                        popover::menu_row(bt, false, None)
                            .id("wb-open-raw-file")
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                popover::close_popup(this, cx, |v| &mut v.board_menu_popup);
                                cx.emit(WhiteboardViewEvent::OpenFile(path.clone()));
                            }))
                            .child(
                                bicons::icon(glyph::FileCode)
                                    .size(px(13.0))
                                    .text_color(bt.text_muted),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(bt.text)
                                    .child("Open .excalidraw JSON in Editor"),
                            ),
                    )
                }),
            |v| &mut v.board_menu_popup,
            cx,
        );

        popover::anchored_menu_below(
            "wb-board-menu-popover",
            card.into_any_element(),
            self.board_menu_popup.closing_since(),
        )
    }

    fn render_top_center_tool_dock(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.element_hover;
        let accent_soft = bt.accent.opacity(0.16);

        self.floating_pill(bt)
            .p(px(3.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .children(WhiteboardTool::ALL.iter().enumerate().map(|(idx, &tool)| {
                let active = self.tool == tool;
                let tip_label = format!("{} ({})", tool.label(), tool.tooltip_shortcut());
                div()
                    .id(SharedString::from(format!("wb-tool-{idx}")))
                    .relative()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if active { accent_soft } else { Hsla::transparent_black() })
                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(move |window, cx| Tooltip::text(tip_label.clone(), window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.tool = tool;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(tool.glyph())
                            .size(px(15.0))
                            .text_color(if active { bt.accent } else { bt.text_muted }),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(1.5))
                            .right(px(3.0))
                            .text_size(px(8.0))
                            .font_family(bt.font_mono.clone())
                            .text_color(if active {
                                bt.accent.opacity(0.85)
                            } else {
                                bt.text_faint.opacity(0.75)
                            })
                            .child(tool.shortcut_hint()),
                    )
            }))
            .child(div().w(px(1.0)).h(px(18.0)).mx(px(3.0)).bg(bt.border_faint))
            .child(
                div()
                    .id("wb-tool-lock")
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(7.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if self.tool_locked {
                        accent_soft
                    } else {
                        Hsla::transparent_black()
                    })
                    .when(!self.tool_locked, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|window, cx| {
                        Tooltip::text("Keep active tool selected after drawing (Q)", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_tool_lock(cx);
                    }))
                    .child(
                        bicons::icon(if self.tool_locked {
                            glyph::Lock
                        } else {
                            glyph::LockOpen
                        })
                        .size(px(13.5))
                        .text_color(if self.tool_locked {
                            bt.accent
                        } else {
                            bt.text_faint
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_top_right_pi_trigger(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.surface_raised_hover;
        let is_open = self.pi_diagram_popup.is_open();

        popover::trigger_press(
            self.floating_pill(bt)
                .id("wb-pi-trigger")
                .relative()
                .h(px(36.0))
                .px(px(11.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .cursor_pointer()
                .when(is_open, |el| el.border_color(bt.accent))
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.pi_diagram_popup.take_press_was_open() {
                        popover::close_popup(this, cx, |v| &mut v.pi_diagram_popup);
                    } else {
                        popover::close_popup(this, cx, |v| &mut v.board_menu_popup);
                        popover::close_popup(this, cx, |v| &mut v.help_popup);
                        this.pi_diagram_popup.open(());
                        if this.pi_tab == PiPopoverTab::AskPi {
                            this.pi_prompt_input.update(cx, |i, cx| i.focus(window, cx));
                        } else {
                            this.mermaid_input.update(cx, |a, cx| a.focus(window, cx));
                        }
                    }
                    cx.notify();
                }))
                .child(if self.pi_running {
                    mini_gradient_spinner("wb-pi-trigger-spin", 2.0, Painter::of(cx), cx)
                        .into_any_element()
                } else {
                    bicons::icon(glyph::Sparkles)
                        .size(px(14.0))
                        .text_color(bt.accent)
                        .into_any_element()
                })
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(bt.text)
                        .child(if self.pi_running {
                            "Generating..."
                        } else {
                            "Diagram with Emu"
                        }),
                )
                .when(self.pi_diagram_popup.get().is_some(), |el| {
                    el.child(self.render_pi_diagram_popover(bt, cx))
                }),
            |v| &mut v.pi_diagram_popup,
            cx,
        )
        .into_any_element()
    }

    fn render_pi_diagram_popover(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.element_hover;

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id("wb-pi-popover-card")
                .w(px(368.0))
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(9.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                // Segmented tabs: Ask Pi Agent | Mermaid -> Shapes
                .child(
                    div()
                        .p(px(2.0))
                        .rounded(px(8.0))
                        .bg(bt.surface)
                        .border_1()
                        .border_color(bt.border_faint)
                        .flex()
                        .gap(px(2.0))
                        .child(
                            div()
                                .id("wb-pi-tab-ask")
                                .flex_1()
                                .h(px(26.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .bg(if self.pi_tab == PiPopoverTab::AskPi {
                                    bt.surface_raised
                                } else {
                                    Hsla::transparent_black()
                                })
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if self.pi_tab == PiPopoverTab::AskPi {
                                    bt.text
                                } else {
                                    bt.text_muted
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pi_tab = PiPopoverTab::AskPi;
                                    this.pi_prompt_input.update(cx, |i, cx| i.focus(window, cx));
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(glyph::Sparkles)
                                        .size(px(12.0))
                                        .text_color(bt.accent),
                                )
                                .child("Ask Emu Agent"),
                        )
                        .child(
                            div()
                                .id("wb-pi-tab-mermaid")
                                .flex_1()
                                .h(px(26.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .cursor_pointer()
                                .bg(if self.pi_tab == PiPopoverTab::Mermaid {
                                    bt.surface_raised
                                } else {
                                    Hsla::transparent_black()
                                })
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if self.pi_tab == PiPopoverTab::Mermaid {
                                    bt.text
                                } else {
                                    bt.text_muted
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pi_tab = PiPopoverTab::Mermaid;
                                    this.mermaid_input.update(cx, |a, cx| a.focus(window, cx));
                                    cx.notify();
                                }))
                                .child(
                                    bicons::icon(glyph::Workflow)
                                        .size(px(12.0))
                                        .text_color(bt.text_muted),
                                )
                                .child("Mermaid → Shapes"),
                        ),
                )
                .when(self.pi_tab == PiPopoverTab::AskPi, |col| {
                    col.child(
                        div()
                            .h(px(34.0))
                            .px(px(9.0))
                            .rounded(px(7.0))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .child(self.pi_prompt_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.0))
                            .children(PI_SUGGESTION_CHIPS.iter().enumerate().map(
                                |(idx, &(label, prompt_text))| {
                                    div()
                                        .id(SharedString::from(format!("wb-pi-chip-{idx}")))
                                        .px(px(8.0))
                                        .py(px(3.5))
                                        .rounded(px(99.0))
                                        .bg(bt.surface)
                                        .border_1()
                                        .border_color(bt.border_faint)
                                        .text_size(px(10.5))
                                        .text_color(bt.text_muted)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(hover_bg))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.pi_prompt_input.update(cx, |i, cx| {
                                                i.set_value(prompt_text, cx);
                                                i.focus(window, cx);
                                            });
                                            cx.notify();
                                        }))
                                        .child(label)
                                },
                            )),
                    )
                    .when(self.pi_running, |el| {
                        el.child(
                            div()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(7.0))
                                .bg(bt.accent.opacity(0.10))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .min_w_0()
                                        .child(mini_gradient_spinner(
                                            "wb-pi-card-spin",
                                            2.0,
                                            Painter::of(cx),
                                            cx,
                                        ))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(11.5))
                                                .text_color(bt.text)
                                                .child(
                                                    self.pi_status_text
                                                        .clone()
                                                        .unwrap_or_else(|| "Running Emu...".to_string()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("wb-pi-stop-btn")
                                        .px(px(7.0))
                                        .py(px(2.5))
                                        .rounded(px(5.0))
                                        .bg(bt.danger.opacity(0.16))
                                        .text_size(px(10.5))
                                        .text_color(bt.danger)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.stop_pi_generation(cx);
                                        }))
                                        .child("Stop"),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("wb-pi-run-btn")
                            .h(px(32.0))
                            .rounded(px(7.0))
                            .bg(bt.accent_strong)
                            .text_color(bt.on_accent)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_pi_diagram_generation(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Sparkles)
                                    .size(px(13.0))
                                    .text_color(bt.on_accent),
                            )
                            .child(if self.pi_running {
                                "Generating Diagram..."
                            } else {
                                "Generate with Emu"
                            }),
                    )
                })
                .when(self.pi_tab == PiPopoverTab::Mermaid, |col| {
                    col.child(
                        div()
                            .rounded(px(7.0))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .overflow_hidden()
                            .child(self.mermaid_input.clone()),
                    )
                    .child(
                        div()
                            .id("wb-mermaid-insert-btn")
                            .h(px(32.0))
                            .rounded(px(7.0))
                            .bg(bt.accent_strong)
                            .text_color(bt.on_accent)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.insert_mermaid_from_input(cx);
                            }))
                            .child(
                                bicons::icon(glyph::Workflow)
                                    .size(px(13.0))
                                    .text_color(bt.on_accent),
                            )
                            .child("Insert Editable Shapes"),
                    )
                })
                .when_some(self.pi_error.clone(), |col, err| {
                    col.child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(bt.danger.opacity(0.12))
                            .text_size(px(11.0))
                            .text_color(bt.danger_muted)
                            .child(err),
                    )
                }),
            |v| &mut v.pi_diagram_popup,
            cx,
        );

        popover::anchored_menu_below_end(
            "wb-pi-diagram-popover",
            card.into_any_element(),
            self.pi_diagram_popup.closing_since(),
        )
    }

    fn render_style_inspector(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let dark_mode = bt.appearance.is_dark();
        let hover_bg = bt.element_hover;
        let accent_soft = bt.accent.opacity(0.16);

        let section_label = |label: &'static str| {
            div()
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(bt.text_faint)
                .child(label)
        };

        let show_arrowheads = self.selection_has_arrow();
        let has_selection = !self.selected_ids.is_empty();

        self.floating_pill(bt)
            .w(px(212.0))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            // 1. Stroke Color
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(section_label("Stroke"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .children(STROKE_SWATCHES.iter().enumerate().map(
                                |(idx, &(hex, name))| {
                                    let active = self.style.stroke_color.eq_ignore_ascii_case(hex);
                                    let swatch_col = adapt_stroke_color(hex, dark_mode, bt.text);
                                    div()
                                        .id(SharedString::from(format!("wb-stroke-{idx}")))
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(6.0))
                                        .bg(swatch_col)
                                        .border_2()
                                        .border_color(if active {
                                            bt.accent
                                        } else {
                                            bt.border_faint
                                        })
                                        .cursor_pointer()
                                        .tooltip(move |w, cx| Tooltip::text(name, w, cx))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let val = hex.to_string();
                                            this.mutate_style(
                                                |s| s.stroke_color = val.clone(),
                                                |el| el.stroke_color = val.clone(),
                                                cx,
                                            );
                                        }))
                                },
                            )),
                    ),
            )
            // 2. Background Fill
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(section_label("Background"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .children(FILL_SWATCHES.iter().enumerate().map(
                                |(idx, &(hex, name))| {
                                    let active =
                                        self.style.background_color.eq_ignore_ascii_case(hex);
                                    let is_none = hex == "transparent";
                                    let bg_col = parse_hex_color(hex)
                                        .unwrap_or(Hsla::transparent_black());
                                    div()
                                        .id(SharedString::from(format!("wb-fill-{idx}")))
                                        .w(px(22.0))
                                        .h(px(22.0))
                                        .rounded(px(6.0))
                                        .bg(if is_none { bt.surface } else { bg_col })
                                        .border_2()
                                        .border_color(if active {
                                            bt.accent
                                        } else {
                                            bt.border
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .tooltip(move |w, cx| Tooltip::text(name, w, cx))
                                        .when(is_none, |el| {
                                            el.child(
                                                bicons::icon(glyph::X)
                                                    .size(px(11.0))
                                                    .text_color(bt.text_faint),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let val = hex.to_string();
                                            this.mutate_style(
                                                |s| {
                                                    s.background_color = val.clone();
                                                    if !is_none && s.fill_style == FillStyle::None {
                                                        s.fill_style = FillStyle::Hachure;
                                                    }
                                                },
                                                |el| {
                                                    el.background_color = val.clone();
                                                    if !is_none && el.fill_style == FillStyle::None
                                                    {
                                                        el.fill_style = FillStyle::Hachure;
                                                    }
                                                },
                                                cx,
                                            );
                                        }))
                                },
                            )),
                    ),
            )
            // 3. Fill Style
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Fill"))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .children(
                                [
                                    (FillStyle::Hachure, "Hachure"),
                                    (FillStyle::CrossHatch, "Cross"),
                                    (FillStyle::Solid, "Solid"),
                                    (FillStyle::None, "None"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (fs, label))| {
                                    let active = self.style.fill_style == fs;
                                    div()
                                        .id(SharedString::from(format!("wb-fstyle-{idx}")))
                                        .flex_1()
                                        .h(px(24.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.0))
                                        .cursor_pointer()
                                        .bg(if active { accent_soft } else { bt.surface })
                                        .text_color(if active { bt.accent } else { bt.text_muted })
                                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_style(
                                                |s| s.fill_style = fs,
                                                |el| el.fill_style = fs,
                                                cx,
                                            );
                                        }))
                                        .child(label)
                                }),
                            ),
                    ),
            )
            // 4. Stroke Width + Stroke Style
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Stroke Width"))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .children(STROKE_WIDTH_PRESETS.iter().enumerate().map(
                                |(idx, &(w, label))| {
                                    let active = (self.style.stroke_width - w).abs() < 0.4;
                                    div()
                                        .id(SharedString::from(format!("wb-sw-{idx}")))
                                        .flex_1()
                                        .h(px(24.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.0))
                                        .cursor_pointer()
                                        .bg(if active { accent_soft } else { bt.surface })
                                        .text_color(if active { bt.accent } else { bt.text_muted })
                                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_style(
                                                |s| s.stroke_width = w,
                                                |el| el.stroke_width = w,
                                                cx,
                                            );
                                        }))
                                        .child(label)
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Stroke Style"))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .children(
                                [
                                    (StrokeStyle::Solid, "Solid"),
                                    (StrokeStyle::Dashed, "Dashed"),
                                    (StrokeStyle::Dotted, "Dotted"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (ss, label))| {
                                    let active = self.style.stroke_style == ss;
                                    div()
                                        .id(SharedString::from(format!("wb-sstyle-{idx}")))
                                        .flex_1()
                                        .h(px(24.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.0))
                                        .cursor_pointer()
                                        .bg(if active { accent_soft } else { bt.surface })
                                        .text_color(if active { bt.accent } else { bt.text_muted })
                                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_style(
                                                |s| s.stroke_style = ss,
                                                |el| el.stroke_style = ss,
                                                cx,
                                            );
                                        }))
                                        .child(label)
                                }),
                            ),
                    ),
            )
            // 5. Sloppiness (Roughness)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Sloppiness"))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .children(Roughness::ALL.iter().enumerate().map(|(idx, &r)| {
                                let active = self.style.roughness == r.as_u8();
                                let short = match r {
                                    Roughness::Architect => "Architect",
                                    Roughness::Artist => "Artist",
                                    Roughness::Cartoonist => "Cartoon",
                                };
                                div()
                                    .id(SharedString::from(format!("wb-rough-{idx}")))
                                    .flex_1()
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.0))
                                    .cursor_pointer()
                                    .bg(if active { accent_soft } else { bt.surface })
                                    .text_color(if active { bt.accent } else { bt.text_muted })
                                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let v = r.as_u8();
                                        this.mutate_style(
                                            |s| s.roughness = v,
                                            |el| el.roughness = v,
                                            cx,
                                        );
                                    }))
                                    .child(short)
                            })),
                    ),
            )
            // 6. Edges + Opacity
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Edges"))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .children([(false, "Sharp"), (true, "Round")].into_iter().enumerate().map(
                                |(idx, (round, label))| {
                                    let active = self.style.roundness == round;
                                    div()
                                        .id(SharedString::from(format!("wb-edge-{idx}")))
                                        .flex_1()
                                        .h(px(24.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(10.0))
                                        .cursor_pointer()
                                        .bg(if active { accent_soft } else { bt.surface })
                                        .text_color(if active { bt.accent } else { bt.text_muted })
                                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_style(
                                                |s| s.roundness = round,
                                                |el| el.roundness = round,
                                                cx,
                                            );
                                        }))
                                        .child(label)
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(section_label("Opacity"))
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .children(OPACITY_PRESETS.iter().enumerate().map(|(idx, &op)| {
                                let active = self.style.opacity == op;
                                div()
                                    .id(SharedString::from(format!("wb-op-{idx}")))
                                    .flex_1()
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(10.0))
                                    .cursor_pointer()
                                    .bg(if active { accent_soft } else { bt.surface })
                                    .text_color(if active { bt.accent } else { bt.text_muted })
                                    .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.mutate_style(
                                            |s| s.opacity = op,
                                            |el| el.opacity = op,
                                            cx,
                                        );
                                    }))
                                    .child(format!("{op}%"))
                            })),
                    ),
            )
            // 7. Arrowhead picker (contextual)
            .when(show_arrowheads, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(section_label("Arrowhead"))
                        .child(
                            div().flex().gap(px(3.0)).children(
                                [
                                    (Arrowhead::Arrow, "→"),
                                    (Arrowhead::Triangle, "▶"),
                                    (Arrowhead::Dot, "●"),
                                    (Arrowhead::Bar, "|"),
                                    (Arrowhead::None, "—"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (ah, label))| {
                                    let active = self.style.end_arrowhead == ah;
                                    div()
                                        .id(SharedString::from(format!("wb-ah-{idx}")))
                                        .flex_1()
                                        .h(px(24.0))
                                        .rounded(px(6.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.0))
                                        .cursor_pointer()
                                        .bg(if active { accent_soft } else { bt.surface })
                                        .text_color(if active { bt.accent } else { bt.text_muted })
                                        .when(!active, |el| el.hover(move |s| s.bg(hover_bg)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.mutate_style(
                                                |s| s.end_arrowhead = ah,
                                                |el| {
                                                    if el.kind == WhiteboardElementKind::Arrow {
                                                        el.end_arrowhead = ah;
                                                    }
                                                },
                                                cx,
                                            );
                                        }))
                                        .child(label)
                                }),
                            ),
                        ),
                )
            })
            // 8. Layers & Actions (when elements are selected)
            .when(has_selection, |col| {
                col.child(div().h(px(1.0)).bg(bt.border_faint))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(section_label("Layers & Actions"))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(3.0))
                                    .child(self.inspector_icon_btn(
                                        "wb-layer-back",
                                        glyph::ChevronsDown,
                                        "Send to Back (⇧[)",
                                        bt,
                                        cx.listener(|this, _, _, cx| {
                                            this.apply_layer_action(LayerAction::SendToBack, cx);
                                        }),
                                    ))
                                    .child(self.inspector_icon_btn(
                                        "wb-layer-bwd",
                                        glyph::ArrowDown,
                                        "Send Backward ([)",
                                        bt,
                                        cx.listener(|this, _, _, cx| {
                                            this.apply_layer_action(LayerAction::SendBackward, cx);
                                        }),
                                    ))
                                    .child(self.inspector_icon_btn(
                                        "wb-layer-fwd",
                                        glyph::ArrowUp,
                                        "Bring Forward (])",
                                        bt,
                                        cx.listener(|this, _, _, cx| {
                                            this.apply_layer_action(LayerAction::BringForward, cx);
                                        }),
                                    ))
                                    .child(self.inspector_icon_btn(
                                        "wb-layer-front",
                                        glyph::ChevronsUp,
                                        "Bring to Front (⇧])",
                                        bt,
                                        cx.listener(|this, _, _, cx| {
                                            this.apply_layer_action(LayerAction::BringToFront, cx);
                                        }),
                                    ))
                                    .child(self.inspector_icon_btn(
                                        "wb-action-dup",
                                        glyph::Copy,
                                        "Duplicate (⌘D)",
                                        bt,
                                        cx.listener(|this, _, _, cx| {
                                            this.duplicate_selected(Vec2::new(24.0, 24.0), cx);
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .id("wb-action-del")
                                            .w(px(28.0))
                                            .h(px(26.0))
                                            .rounded(px(6.0))
                                            .bg(bt.danger.opacity(0.12))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .tooltip(|w, cx| {
                                                Tooltip::text("Delete (Backspace)", w, cx)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.delete_selected(cx);
                                            }))
                                            .child(
                                                bicons::icon(glyph::Trash)
                                                    .size(px(13.0))
                                                    .text_color(bt.danger),
                                            ),
                                    ),
                            ),
                    )
            })
            .into_any_element()
    }

    fn inspector_icon_btn(
        &self,
        id: &'static str,
        icon_bytes: &'static [u8],
        tip: &'static str,
        bt: &BezelTheme,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let hover_bg = bt.element_hover;
        div()
            .id(id)
            .w(px(28.0))
            .h(px(26.0))
            .rounded(px(6.0))
            .bg(bt.surface)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .tooltip(move |w, cx| Tooltip::text(tip, w, cx))
            .on_click(on_click)
            .child(
                bicons::icon(icon_bytes)
                    .size(px(13.0))
                    .text_color(bt.text_muted),
            )
            .into_any_element()
    }

    fn render_bottom_left_hud(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.element_hover;
        let accent_soft = bt.accent.opacity(0.16);
        let zoom_pct = (self.camera.zoom * 100.0).round() as i32;
        let can_undo = self.history.can_undo();
        let can_redo = self.history.can_redo();
        let show_grid = self.doc.app_state.show_grid;
        let snap_grid = self.doc.app_state.snap_to_grid;

        self.floating_pill(bt)
            .p(px(3.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                div()
                    .id("wb-zoom-out")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::text("Zoom out (⌘-)", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_by_factor(1.0 / 1.2, this.viewport_center_screen(), cx);
                    }))
                    .child(bicons::icon(glyph::Minus).size(px(13.0)).text_color(bt.text_muted)),
            )
            .child(
                div()
                    .id("wb-zoom-reset")
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::text("Reset zoom to 100% (⌘0)", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.reset_zoom(cx)))
                    .child(
                        div()
                            .min_w(px(36.0))
                            .text_center()
                            .text_size(px(11.0))
                            .font_family(bt.font_mono.clone())
                            .text_color(bt.text)
                            .child(format!("{zoom_pct}%")),
                    ),
            )
            .child(
                div()
                    .id("wb-zoom-in")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::text("Zoom in (⌘+)", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.zoom_by_factor(1.2, this.viewport_center_screen(), cx);
                    }))
                    .child(bicons::icon(glyph::Plus).size(px(13.0)).text_color(bt.text_muted)),
            )
            .child(
                div()
                    .id("wb-zoom-fit")
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(|w, cx| Tooltip::text("Fit all elements (⇧1)", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.fit_all_elements(cx)))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bt.text_muted)
                            .child("Fit"),
                    ),
            )
            .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(bt.border_faint))
            .child(
                div()
                    .id("wb-undo")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(can_undo, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|w, cx| Tooltip::text("Undo (⌘Z)", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx)))
                    .child(
                        bicons::icon(glyph::Undo2)
                            .size(px(13.5))
                            .text_color(if can_undo { bt.text_muted } else { bt.text_faint.opacity(0.4) }),
                    ),
            )
            .child(
                div()
                    .id("wb-redo")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(can_redo, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|w, cx| Tooltip::text("Redo (⌘⇧Z)", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.redo(cx)))
                    .child(
                        bicons::icon(glyph::Redo2)
                            .size(px(13.5))
                            .text_color(if can_redo { bt.text_muted } else { bt.text_faint.opacity(0.4) }),
                    ),
            )
            .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(bt.border_faint))
            .child(
                div()
                    .id("wb-toggle-grid")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if show_grid { accent_soft } else { Hsla::transparent_black() })
                    .when(!show_grid, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|w, cx| Tooltip::text("Toggle dot grid", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.doc.app_state.show_grid = !this.doc.app_state.show_grid;
                        this.schedule_autosave(cx);
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::Grid3x3)
                            .size(px(13.5))
                            .text_color(if show_grid { bt.accent } else { bt.text_faint }),
                    ),
            )
            .child(
                div()
                    .id("wb-toggle-snap")
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if snap_grid { accent_soft } else { Hsla::transparent_black() })
                    .when(!snap_grid, |el| el.hover(move |s| s.bg(hover_bg)))
                    .tooltip(|w, cx| Tooltip::text("Toggle snap to grid", w, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.doc.app_state.snap_to_grid = !this.doc.app_state.snap_to_grid;
                        this.schedule_autosave(cx);
                        cx.notify();
                    }))
                    .child(
                        bicons::icon(glyph::Magnet)
                            .size(px(13.5))
                            .text_color(if snap_grid { bt.accent } else { bt.text_faint }),
                    ),
            )
            .into_any_element()
    }

    fn render_bottom_right_help(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let hover_bg = bt.surface_raised_hover;
        popover::trigger_press(
            self.floating_pill(bt)
                .id("wb-help-trigger")
                .relative()
                .w(px(32.0))
                .h(px(32.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .tooltip(|w, cx| Tooltip::text("Keyboard shortcuts", w, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.help_popup.take_press_was_open() {
                        popover::close_popup(this, cx, |v| &mut v.help_popup);
                    } else {
                        popover::close_popup(this, cx, |v| &mut v.board_menu_popup);
                        popover::close_popup(this, cx, |v| &mut v.pi_diagram_popup);
                        this.help_popup.open(());
                    }
                    cx.notify();
                }))
                .child(
                    bicons::icon(glyph::CircleQuestionMark)
                        .size(px(15.0))
                        .text_color(bt.text_muted),
                )
                .when(self.help_popup.get().is_some(), |el| {
                    el.child(self.render_help_popover(bt, cx))
                }),
            |v| &mut v.help_popup,
            cx,
        )
        .into_any_element()
    }

    fn render_help_popover(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let shortcuts: &[(&str, &str)] = &[
            ("1–9 / V R D O A L P T S F E", "Switch tool"),
            ("Space + Drag / Middle Drag", "Pan canvas"),
            ("⌘ + Scroll / ⌘+ / ⌘- / ⌘0", "Zoom / reset"),
            ("⇧1", "Fit all elements"),
            ("Double-click / Enter", "Edit element label"),
            ("Shift + Drag", "Square / 45° snap"),
            ("Option + Drag / ⌘D", "Duplicate selection"),
            ("⌘Z / ⌘⇧Z", "Undo / Redo"),
            ("[ / ] (with ⇧)", "Layer order"),
            ("Q", "Lock active tool"),
            ("⌘S", "Save .excalidraw"),
        ];

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .id("wb-help-card")
                .w(px(284.0))
                .p(px(10.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(popover::menu_heading(bt, "Whiteboard Shortcuts"))
                .children(shortcuts.iter().map(|&(keys, desc)| {
                    div()
                        .px(px(6.0))
                        .py(px(2.5))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(bt.text_muted)
                                .child(desc),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_family(bt.font_mono.clone())
                                .text_color(bt.text_faint)
                                .child(keys),
                        )
                })),
            |v| &mut v.help_popup,
            cx,
        );

        popover::anchored_menu_above_end(
            "wb-help-popover",
            card.into_any_element(),
            self.help_popup.closing_since(),
        )
    }

    fn render_inline_text_editor(&self, bt: &BezelTheme) -> Option<AnyElement> {
        let editing_id = self.editing_element_id.as_deref()?;
        let el = self
            .doc
            .elements
            .iter()
            .find(|e| !e.is_deleted && e.id == editing_id)?;

        let b = el.world_bounds();
        let center_world = match el.kind {
            WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
                let pts = el.world_points();
                if pts.len() >= 2 {
                    let m = pts.len() / 2;
                    pts[m - 1].lerp(pts[m], 0.5)
                } else {
                    b.center()
                }
            }
            WhiteboardElementKind::Frame => Vec2::new(b.min_x() + 90.0, b.min_y() - 16.0),
            _ => b.center(),
        };
        let screen_center = self.camera.world_to_screen(center_world);
        let box_w = ((b.width * self.camera.zoom) as f32).clamp(160.0, 320.0);
        let box_h = 34.0_f32;
        let left = (screen_center.x as f32 - box_w * 0.5).max(16.0);
        let top = (screen_center.y as f32 - box_h * 0.5).max(56.0);

        Some(
            div()
                .occlude()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(box_w))
                .h(px(box_h))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(bt.surface_overlay)
                .border_2()
                .border_color(bt.accent)
                .shadow(content_shadows())
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(self.inline_text_input.clone())
                .into_any_element(),
        )
    }
}

impl Render for WhiteboardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Fit elements once canvas bounds are measured on initial load
        if self.needs_initial_fit && self.canvas_bounds.get().is_some() {
            let (w, h) = self.viewport_size();
            self.camera.fit_elements(&self.doc.elements, w, h, 88.0);
            self.needs_initial_fit = false;
        }

        let bt = BezelTheme::of(cx).clone();
        let dark_mode = bt.appearance.is_dark();

        let (preview_element, snap_target, marquee) = match &self.interaction {
            InteractionMode::Creating {
                element,
                snap_target,
                ..
            } => (Some((**element).clone()), snap_target.clone(), None),
            InteractionMode::MarqueeSelecting {
                start_world,
                current_world,
                ..
            } => (
                None,
                None,
                Some(WorldRect::from_min_max(
                    start_world.x,
                    start_world.y,
                    current_world.x,
                    current_world.y,
                )),
            ),
            _ => (None, None, None),
        };

        let render_snapshot = CanvasRenderSnapshot {
            elements: self.doc.elements.clone(),
            preview_element,
            snap_target,
            marquee,
            selected_ids: self.selected_ids.clone(),
            editing_id: self.editing_element_id.clone(),
            camera: self.camera,
            show_grid: self.doc.app_state.show_grid,
            grid_size: self.doc.app_state.grid_size.unwrap_or(20),
            dark_mode,
            canvas_bg: bt.bg,
            grid_dot_color: bt.canvas_grid,
            ink_text: bt.text,
            accent: bt.accent,
            surface_overlay: bt.surface_overlay,
            font_sans: ui_font_sans(&bt),
        };

        let bounds_cell = Rc::clone(&self.canvas_bounds);
        let show_inspector = self.tool.is_drawing_tool() || !self.selected_ids.is_empty();
        let cursor = self.active_cursor();

        div()
            .id("whiteboard-view-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(bt.bg)
            .font_family(bt.font_sans.clone())
            .cursor(cursor)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_key_up(cx.listener(Self::handle_key_up))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::handle_canvas_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::handle_canvas_mouse_down))
            .on_mouse_move(cx.listener(Self::handle_canvas_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::handle_canvas_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::handle_canvas_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::handle_canvas_mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::handle_canvas_mouse_up))
            .on_scroll(cx.listener(Self::handle_canvas_scroll))
            // 1. Full-bleed 120fps GPUI vector canvas
            .child(
                canvas(
                    move |bounds, _window, _cx| {
                        bounds_cell.set(Some(bounds));
                        bounds
                    },
                    move |bounds, _, window, cx| {
                        paint_whiteboard_canvas(bounds, &render_snapshot, window, cx);
                    },
                )
                .size_full(),
            )
            // 2. Inline label editor overlay
            .when_some(self.render_inline_text_editor(&bt), |root, editor| {
                root.child(editor)
            })
            // 3. Top-left board bar
            .child(
                div()
                    .absolute()
                    .top(px(12.0))
                    .left(px(14.0))
                    .child(self.render_top_left_board_bar(&bt, cx)),
            )
            // 4. Top-center Excalidraw tool dock
            .child(
                div()
                    .absolute()
                    .top(px(12.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(self.render_top_center_tool_dock(&bt, cx)),
            )
            // 5. Top-right Pi diagram trigger + popover
            .child(
                div()
                    .absolute()
                    .top(px(12.0))
                    .right(px(14.0))
                    .child(self.render_top_right_pi_trigger(&bt, cx)),
            )
            // 6. Left floating style inspector
            .when(show_inspector, |root| {
                root.child(
                    div()
                        .absolute()
                        .top(px(62.0))
                        .left(px(14.0))
                        .child(self.render_style_inspector(&bt, cx)),
                )
            })
            // 7. Bottom-left zoom, undo/redo, grid & snap HUD
            .child(
                div()
                    .absolute()
                    .bottom(px(14.0))
                    .left(px(14.0))
                    .child(self.render_bottom_left_hud(&bt, cx)),
            )
            // 8. Bottom-center calm status toast
            .when_some(self.status_toast.clone(), |root, toast| {
                root.child(
                    div()
                        .absolute()
                        .bottom(px(18.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .occlude()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(99.0))
                                .bg(bt.surface_overlay)
                                .border_1()
                                .border_color(bt.border)
                                .shadow(frame_shadows())
                                .text_size(px(11.5))
                                .text_color(bt.text)
                                .child(toast),
                        ),
                )
            })
            // 9. Bottom-right help shortcuts trigger
            .child(
                div()
                    .absolute()
                    .bottom(px(14.0))
                    .right(px(14.0))
                    .child(self.render_bottom_right_help(&bt, cx)),
            )
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_lock_falls_back_for_other_and_unsaved_boards() {
        let settings = term_core::AppSettings {
            whiteboard_tool_lock: false,
            whiteboard_lock_by_path: [(PathBuf::from("/a/board"), true)].into(),
            ..Default::default()
        };
        assert!(tool_lock_for(Some(Path::new("/a/board")), &settings));
        assert!(!tool_lock_for(Some(Path::new("/b/board")), &settings));
        assert!(!tool_lock_for(None, &settings));
    }

    #[test]
    fn tool_shortcut_mapping_covers_all_excalidraw_keys() {
        assert_eq!(WhiteboardTool::from_key("1"), Some(WhiteboardTool::Select));
        assert_eq!(WhiteboardTool::from_key("v"), Some(WhiteboardTool::Select));
        assert_eq!(WhiteboardTool::from_key("V"), Some(WhiteboardTool::Select));
        assert_eq!(WhiteboardTool::from_key("h"), Some(WhiteboardTool::Hand));
        assert_eq!(WhiteboardTool::from_key("2"), Some(WhiteboardTool::Rectangle));
        assert_eq!(WhiteboardTool::from_key("r"), Some(WhiteboardTool::Rectangle));
        assert_eq!(WhiteboardTool::from_key("3"), Some(WhiteboardTool::Diamond));
        assert_eq!(WhiteboardTool::from_key("d"), Some(WhiteboardTool::Diamond));
        assert_eq!(WhiteboardTool::from_key("4"), Some(WhiteboardTool::Ellipse));
        assert_eq!(WhiteboardTool::from_key("o"), Some(WhiteboardTool::Ellipse));
        assert_eq!(WhiteboardTool::from_key("5"), Some(WhiteboardTool::Arrow));
        assert_eq!(WhiteboardTool::from_key("a"), Some(WhiteboardTool::Arrow));
        assert_eq!(WhiteboardTool::from_key("6"), Some(WhiteboardTool::Line));
        assert_eq!(WhiteboardTool::from_key("l"), Some(WhiteboardTool::Line));
        assert_eq!(WhiteboardTool::from_key("7"), Some(WhiteboardTool::Freedraw));
        assert_eq!(WhiteboardTool::from_key("p"), Some(WhiteboardTool::Freedraw));
        assert_eq!(WhiteboardTool::from_key("8"), Some(WhiteboardTool::Text));
        assert_eq!(WhiteboardTool::from_key("t"), Some(WhiteboardTool::Text));
        assert_eq!(WhiteboardTool::from_key("9"), Some(WhiteboardTool::StickyNote));
        assert_eq!(WhiteboardTool::from_key("s"), Some(WhiteboardTool::StickyNote));
        assert_eq!(WhiteboardTool::from_key("f"), Some(WhiteboardTool::Frame));
        assert_eq!(WhiteboardTool::from_key("e"), Some(WhiteboardTool::Eraser));
        assert_eq!(WhiteboardTool::from_key("z"), None);
    }

    #[test]
    fn hex_parsing_and_dark_mode_ink_adaptation() {
        let red = parse_hex_color("#e03131").expect("parse 6-digit hex");
        assert!(red.s > 0.5);
        assert!(parse_hex_color("#fff").is_some());
        assert!(parse_hex_color("#1971c280").is_some());
        assert!(parse_hex_color("transparent").is_none());

        let light_ink = Hsla::white();
        let adapted_dark = adapt_stroke_color("#1e1e1e", true, light_ink);
        assert_eq!(adapted_dark, light_ink);

        let adapted_light = adapt_stroke_color("#1e1e1e", false, light_ink);
        assert!(adapted_light.l < 0.2);

        // Dark chromatic blue gets lifted in dark mode so it remains crisp
        let blue_dark = adapt_stroke_color("#1971c2", true, light_ink);
        assert!(blue_dark.l >= 0.54);
        assert!(blue_dark.s > 0.5);
    }

    #[test]
    fn element_property_updates_and_layer_reordering() {
        let mut a = WhiteboardElement::new_shape(WhiteboardElementKind::Rectangle, 0.0, 0.0, 100.0, 60.0);
        let mut b = WhiteboardElement::new_shape(WhiteboardElementKind::Ellipse, 120.0, 0.0, 80.0, 80.0);
        let c = WhiteboardElement::new_shape(WhiteboardElementKind::Diamond, 240.0, 0.0, 90.0, 90.0);
        a.id = "a".to_string();
        b.id = "b".to_string();
        let mut c = c;
        c.id = "c".to_string();
        let mut elements = vec![a, b, c];

        let changed = apply_style_to_selected(&mut elements, &["a".to_string(), "c".to_string()], |el| {
            el.stroke_color = "#e03131".to_string();
            el.roughness = 2;
            el.fill_style = FillStyle::Solid;
        });
        assert!(changed);
        assert_eq!(elements[0].stroke_color, "#e03131");
        assert_eq!(elements[0].roughness, 2);
        assert_eq!(elements[1].stroke_color, "#1e1e1e");
        assert_eq!(elements[2].fill_style, FillStyle::Solid);

        // Bring "a" forward -> ["b", "a", "c"]
        assert!(reorder_selected_elements(&mut elements, &["a".to_string()], LayerAction::BringForward));
        assert_eq!(
            elements.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "c"]
        );

        // Bring "b" to front -> ["a", "c", "b"]
        assert!(reorder_selected_elements(&mut elements, &["b".to_string()], LayerAction::BringToFront));
        assert_eq!(
            elements.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "c", "b"]
        );

        // Send "b" to back -> ["b", "a", "c"]
        assert!(reorder_selected_elements(&mut elements, &["b".to_string()], LayerAction::SendToBack));
        assert_eq!(
            elements.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a", "c"]
        );
    }

    #[test]
    fn shift_constrain_square_and_45_degree_angle() {
        let sq = constrain_rect_drag(Vec2::new(10.0, 20.0), Vec2::new(90.0, 50.0), true);
        assert!((sq.width - 80.0).abs() < 1e-6);
        assert!((sq.height - 80.0).abs() < 1e-6);

        let snapped = constrain_line_endpoint(Vec2::new(0.0, 0.0), Vec2::new(100.0, 12.0), true);
        assert!(snapped.y.abs() < 1e-6);
        assert!((snapped.x - 100.0).abs() < 1.5);
    }
}
