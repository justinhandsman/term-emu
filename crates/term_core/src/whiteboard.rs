use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::f64::consts::PI;
use std::fmt::Write as _;
use std::fs;
use std::ops::{Add, Sub};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;
use uuid::Uuid;

/// Maximum `.excalidraw` file size allowed when loading from disk (4 MiB).
pub const MAX_WHITEBOARD_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Default maximum undo/redo snapshots retained in [`WhiteboardHistory`].
pub const DEFAULT_HISTORY_MAX_ENTRIES: usize = 100;

/// Minimum and maximum allowed camera zoom factors.
pub const MIN_CAMERA_ZOOM: f64 = 0.1;
pub const MAX_CAMERA_ZOOM: f64 = 6.0;

static SEED_COUNTER: AtomicU64 = AtomicU64::new(0x5EED_CAFE_1234_5678);

fn generate_seed() -> u64 {
    let n = SEED_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rng = SeededRng::new(n);
    rng.next_u64() & 0x7FFF_FFFF
}

fn default_doc_type() -> String {
    "excalidraw".to_string()
}

fn default_doc_version() -> u32 {
    2
}

fn default_doc_source() -> String {
    "term-emu".to_string()
}

fn default_files_map() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn default_grid_size() -> Option<u32> {
    Some(20)
}

fn default_true() -> bool {
    true
}

fn default_zoom() -> f64 {
    1.0
}

fn default_stroke_color() -> String {
    "#1e1e1e".to_string()
}

fn default_background_color() -> String {
    "transparent".to_string()
}

fn default_stroke_width() -> f64 {
    2.0
}

fn default_roughness() -> u8 {
    1
}

fn default_opacity() -> u8 {
    100
}

fn default_font_size() -> f64 {
    18.0
}

fn default_arrow_gap() -> f64 {
    4.0
}

fn deserialize_arrowhead_or_null<'de, D>(deserializer: D) -> std::result::Result<Arrowhead, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer)?;
    let Some(raw) = opt else {
        return Ok(Arrowhead::None);
    };
    Ok(match raw.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "null" => Arrowhead::None,
        "arrow" | "crowfoot_one" | "crowfoot_many" => Arrowhead::Arrow,
        "triangle" | "triangle_outline" | "diamond" | "diamond_outline" => Arrowhead::Triangle,
        "dot" | "circle" | "circle_outline" => Arrowhead::Dot,
        "bar" => Arrowhead::Bar,
        _ => Arrowhead::Arrow,
    })
}

fn deserialize_roundness_compat<'de, D>(deserializer: D) -> std::result::Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    Ok(match val {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::Null => false,
        serde_json::Value::Object(_) => true,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|f| f > 0.0),
        _ => false,
    })
}

// ============================================================================
// 1. Official `.excalidraw` v2 Compatible Data Model
// ============================================================================

/// Top-level `.excalidraw` v2 compatible whiteboard document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WhiteboardDocument {
    #[serde(rename = "type", default = "default_doc_type")]
    pub doc_type: String,
    #[serde(default = "default_doc_version")]
    pub version: u32,
    #[serde(default = "default_doc_source")]
    pub source: String,
    #[serde(default)]
    pub elements: Vec<WhiteboardElement>,
    #[serde(rename = "appState", default)]
    pub app_state: WhiteboardAppState,
    #[serde(default = "default_files_map")]
    pub files: serde_json::Value,
}

impl Default for WhiteboardDocument {
    fn default() -> Self {
        Self::new()
    }
}

impl WhiteboardDocument {
    pub fn new() -> Self {
        Self {
            doc_type: default_doc_type(),
            version: default_doc_version(),
            source: default_doc_source(),
            elements: Vec::new(),
            app_state: WhiteboardAppState::default(),
            files: default_files_map(),
        }
    }

    pub fn active_element_count(&self) -> usize {
        self.elements.iter().filter(|el| !el.is_deleted).count()
    }
}

/// View & grid state serialized under `"appState"` in `.excalidraw` v2 files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WhiteboardAppState {
    #[serde(rename = "viewBackgroundColor", default)]
    pub view_background_color: Option<String>,
    #[serde(rename = "gridSize", default = "default_grid_size")]
    pub grid_size: Option<u32>,
    #[serde(rename = "snapToGrid", default)]
    pub snap_to_grid: bool,
    #[serde(rename = "showGrid", default = "default_true")]
    pub show_grid: bool,
    #[serde(default)]
    pub camera_x: f64,
    #[serde(default)]
    pub camera_y: f64,
    #[serde(default = "default_zoom")]
    pub camera_zoom: f64,
}

impl Default for WhiteboardAppState {
    fn default() -> Self {
        Self {
            view_background_color: None,
            grid_size: default_grid_size(),
            snap_to_grid: false,
            show_grid: true,
            camera_x: 0.0,
            camera_y: 0.0,
            camera_zoom: 1.0,
        }
    }
}

/// Element geometry type matching Excalidraw v2 `"type"` tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WhiteboardElementKind {
    #[serde(rename = "rectangle", alias = "image")]
    Rectangle,
    #[serde(rename = "diamond")]
    Diamond,
    #[serde(rename = "ellipse")]
    Ellipse,
    #[serde(rename = "arrow")]
    Arrow,
    #[serde(rename = "line")]
    Line,
    #[serde(rename = "freedraw")]
    Freedraw,
    #[serde(rename = "text")]
    Text,
    #[serde(rename = "stickyNote", alias = "sticky_note")]
    StickyNote,
    #[serde(rename = "frame")]
    Frame,
}

impl WhiteboardElementKind {
    pub fn is_linear(self) -> bool {
        matches!(self, Self::Arrow | Self::Line | Self::Freedraw)
    }

    pub fn is_bindable_shape(self) -> bool {
        matches!(
            self,
            Self::Rectangle | Self::Diamond | Self::Ellipse | Self::StickyNote | Self::Text
        )
    }
}

/// Stroke dash pattern for element outlines and connectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StrokeStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// Interior fill treatment for closed shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum FillStyle {
    None,
    Solid,
    #[default]
    Hachure,
    #[serde(alias = "cross_hatch", alias = "crossHatch")]
    CrossHatch,
}

/// Hand-drawn sloppiness tier mapped cleanly to Excalidraw roughness values `0`, `1`, `2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Roughness {
    Architect = 0,
    #[default]
    Artist = 1,
    Cartoonist = 2,
}

impl Roughness {
    pub const ALL: &'static [Roughness] = &[Self::Architect, Self::Artist, Self::Cartoonist];

    pub fn as_u8(self) -> u8 {
        match self {
            Self::Architect => 0,
            Self::Artist => 1,
            Self::Cartoonist => 2,
        }
    }

    pub fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Architect,
            1 => Self::Artist,
            _ => Self::Cartoonist,
        }
    }

    pub fn as_f32(self) -> f32 {
        match self {
            Self::Architect => 0.0,
            Self::Artist => 1.2,
            Self::Cartoonist => 2.4,
        }
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.as_f32())
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Architect => "Architect",
            Self::Artist => "Artist",
            Self::Cartoonist => "Cartoonist",
        }
    }
}

/// Arrow endpoint cap style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Arrowhead {
    #[default]
    None,
    Arrow,
    Triangle,
    Dot,
    Bar,
}

/// Binding linking an arrow/line endpoint to a target shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrowBinding {
    #[serde(rename = "elementId")]
    pub element_id: String,
    #[serde(default)]
    pub focus: f64,
    #[serde(default = "default_arrow_gap")]
    pub gap: f64,
}

impl ArrowBinding {
    pub fn new(element_id: impl Into<String>, focus: f64, gap: f64) -> Self {
        Self {
            element_id: element_id.into(),
            focus,
            gap,
        }
    }
}

/// Single drawable element on the Excalidraw whiteboard canvas.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WhiteboardElement {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: WhiteboardElementKind,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub angle: f64,
    #[serde(rename = "strokeColor", default = "default_stroke_color")]
    pub stroke_color: String,
    #[serde(rename = "backgroundColor", default = "default_background_color")]
    pub background_color: String,
    #[serde(rename = "fillStyle", default)]
    pub fill_style: FillStyle,
    #[serde(rename = "strokeWidth", default = "default_stroke_width")]
    pub stroke_width: f64,
    #[serde(rename = "strokeStyle", default)]
    pub stroke_style: StrokeStyle,
    #[serde(default = "default_roughness")]
    pub roughness: u8,
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    #[serde(
        default = "default_true",
        deserialize_with = "deserialize_roundness_compat"
    )]
    pub roundness: bool,
    #[serde(default = "generate_seed")]
    pub seed: u64,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(rename = "fontSize", default = "default_font_size")]
    pub font_size: f64,
    #[serde(default)]
    pub points: Vec<[f64; 2]>,
    #[serde(rename = "startBinding", default)]
    pub start_binding: Option<ArrowBinding>,
    #[serde(rename = "endBinding", default)]
    pub end_binding: Option<ArrowBinding>,
    #[serde(
        rename = "startArrowhead",
        default,
        deserialize_with = "deserialize_arrowhead_or_null"
    )]
    pub start_arrowhead: Arrowhead,
    #[serde(
        rename = "endArrowhead",
        default,
        deserialize_with = "deserialize_arrowhead_or_null"
    )]
    pub end_arrowhead: Arrowhead,
    #[serde(rename = "groupIds", default)]
    pub group_ids: Vec<String>,
    #[serde(rename = "frameId", default)]
    pub frame_id: Option<String>,
    #[serde(rename = "isDeleted", default)]
    pub is_deleted: bool,
}

impl WhiteboardElement {
    fn base(kind: WhiteboardElementKind, x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            kind,
            x,
            y,
            width,
            height,
            angle: 0.0,
            stroke_color: default_stroke_color(),
            background_color: default_background_color(),
            fill_style: FillStyle::Hachure,
            stroke_width: default_stroke_width(),
            stroke_style: StrokeStyle::Solid,
            roughness: default_roughness(),
            opacity: default_opacity(),
            roundness: true,
            seed: generate_seed(),
            text: None,
            font_size: default_font_size(),
            points: Vec::new(),
            start_binding: None,
            end_binding: None,
            start_arrowhead: Arrowhead::None,
            end_arrowhead: if kind == WhiteboardElementKind::Arrow {
                Arrowhead::Arrow
            } else {
                Arrowhead::None
            },
            group_ids: Vec::new(),
            frame_id: None,
            is_deleted: false,
        }
    }

    pub fn new_shape(
        kind: WhiteboardElementKind,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Self {
        Self::base(kind, x, y, width, height)
    }

    pub fn new_connector(kind: WhiteboardElementKind, start: Vec2, end: Vec2) -> Self {
        let connector_kind = match kind {
            WhiteboardElementKind::Line => WhiteboardElementKind::Line,
            _ => WhiteboardElementKind::Arrow,
        };
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let mut el = Self::base(connector_kind, start.x, start.y, dx.abs(), dy.abs());
        el.fill_style = FillStyle::None;
        el.points = vec![[0.0, 0.0], [dx, dy]];
        el.end_arrowhead = if connector_kind == WhiteboardElementKind::Arrow {
            Arrowhead::Arrow
        } else {
            Arrowhead::None
        };
        el
    }

    pub fn new_freedraw(origin: Vec2, points: Vec<[f64; 2]>) -> Self {
        let mut el = Self::base(WhiteboardElementKind::Freedraw, origin.x, origin.y, 0.0, 0.0);
        el.fill_style = FillStyle::None;
        el.points = if points.is_empty() {
            vec![[0.0, 0.0]]
        } else {
            points
        };
        el.sync_bounds_from_points();
        el
    }

    pub fn new_text(x: f64, y: f64, text: impl Into<String>, font_size: f64) -> Self {
        let content = text.into();
        let size = font_size.clamp(10.0, 96.0);
        let max_line_chars = content
            .lines()
            .map(|l| l.chars().count())
            .max()
            .unwrap_or(1)
            .max(1);
        let line_count = content.lines().count().max(1);
        let width = (max_line_chars as f64 * size * 0.62).max(40.0);
        let height = (line_count as f64 * size * 1.35).max(size * 1.35);
        let mut el = Self::base(WhiteboardElementKind::Text, x, y, width, height);
        el.fill_style = FillStyle::None;
        el.roughness = 0;
        el.font_size = size;
        el.text = Some(content);
        el
    }

    pub fn new_sticky(
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        text: impl Into<String>,
    ) -> Self {
        let mut el = Self::base(WhiteboardElementKind::StickyNote, x, y, width, height);
        el.stroke_color = "#e09f1f".to_string();
        el.background_color = "#fff3bf".to_string();
        el.fill_style = FillStyle::Solid;
        el.roundness = true;
        el.roughness = 1;
        el.font_size = 16.0;
        el.text = Some(text.into());
        el
    }

    pub fn new_frame(
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        title: impl Into<String>,
    ) -> Self {
        let mut el = Self::base(WhiteboardElementKind::Frame, x, y, width, height);
        el.stroke_color = "#868e96".to_string();
        el.background_color = "transparent".to_string();
        el.fill_style = FillStyle::None;
        el.stroke_width = 1.5;
        el.stroke_style = StrokeStyle::Dashed;
        el.roughness = 0;
        el.roundness = true;
        el.font_size = 14.0;
        el.text = Some(title.into());
        el
    }

    /// Returns absolute world-space points for linear/freedraw elements.
    pub fn world_points(&self) -> Vec<Vec2> {
        self.points
            .iter()
            .map(|p| Vec2::new(self.x + p[0], self.y + p[1]))
            .collect()
    }

    /// Recomputes `width` and `height` from `points` for linear/freedraw elements.
    pub fn sync_bounds_from_points(&mut self) {
        if self.points.is_empty() {
            return;
        }
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in &self.points {
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
        }
        if min_x.is_finite() && max_x.is_finite() {
            self.width = (max_x - min_x).abs();
            self.height = (max_y - min_y).abs();
        }
    }

    /// Normalized axis-aligned bounding box in world coordinates.
    pub fn world_bounds(&self) -> WorldRect {
        if self.kind.is_linear() && !self.points.is_empty() {
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for p in &self.points {
                let wx = self.x + p[0];
                let wy = self.y + p[1];
                min_x = min_x.min(wx);
                max_x = max_x.max(wx);
                min_y = min_y.min(wy);
                max_y = max_y.max(wy);
            }
            WorldRect::from_min_max(min_x, min_y, max_x, max_y)
        } else {
            let x0 = self.x.min(self.x + self.width);
            let y0 = self.y.min(self.y + self.height);
            WorldRect {
                x: x0,
                y: y0,
                width: self.width.abs(),
                height: self.height.abs(),
            }
        }
    }
}

// ============================================================================
// 2. Deterministic Seeded Rough.js Geometry Engine (Pure Math, Zero Flicker)
// ============================================================================

/// 2D point or vector in world or screen space.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn scale(self, s: f64) -> Self {
        Self::new(self.x * s, self.y * s)
    }

    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y
    }

    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }

    pub fn distance_to(self, other: Self) -> f64 {
        (self - other).length()
    }

    pub fn normalized(self) -> Self {
        let len = self.length();
        if len <= 1e-9 {
            Self::ZERO
        } else {
            Self::new(self.x / len, self.y / len)
        }
    }

    pub fn perp(self) -> Self {
        Self::new(-self.y, self.x)
    }

    pub fn lerp(self, other: Self, t: f64) -> Self {
        Self::new(
            self.x + (other.x - self.x) * t,
            self.y + (other.y - self.y) * t,
        )
    }
}

impl Add for Vec2 {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self::new(self.x + other.x, self.y + other.y)
    }
}

impl Sub for Vec2 {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self::new(self.x - other.x, self.y - other.y)
    }
}

/// Axis-aligned rectangle in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WorldRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl WorldRect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        let min_x = x.min(x + width);
        let min_y = y.min(y + height);
        Self {
            x: min_x,
            y: min_y,
            width: width.abs(),
            height: height.abs(),
        }
    }

    pub fn from_min_max(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        let x0 = min_x.min(max_x);
        let y0 = min_y.min(max_y);
        let x1 = min_x.max(max_x);
        let y1 = min_y.max(max_y);
        Self {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        }
    }

    pub fn min_x(&self) -> f64 {
        self.x.min(self.x + self.width)
    }

    pub fn max_x(&self) -> f64 {
        self.x.max(self.x + self.width)
    }

    pub fn min_y(&self) -> f64 {
        self.y.min(self.y + self.height)
    }

    pub fn max_y(&self) -> f64 {
        self.y.max(self.y + self.height)
    }

    pub fn center(&self) -> Vec2 {
        Vec2::new(
            (self.min_x() + self.max_x()) * 0.5,
            (self.min_y() + self.max_y()) * 0.5,
        )
    }

    pub fn intersects(&self, other: WorldRect) -> bool {
        self.min_x() <= other.max_x()
            && self.max_x() >= other.min_x()
            && self.min_y() <= other.max_y()
            && self.max_y() >= other.min_y()
    }

    pub fn contains_point(&self, pt: Vec2) -> bool {
        pt.x >= self.min_x()
            && pt.x <= self.max_x()
            && pt.y >= self.min_y()
            && pt.y <= self.max_y()
    }

    pub fn expanded(&self, margin: f64) -> WorldRect {
        WorldRect::from_min_max(
            self.min_x() - margin,
            self.min_y() - margin,
            self.max_x() + margin,
            self.max_y() + margin,
        )
    }

    pub fn union(&self, other: WorldRect) -> WorldRect {
        WorldRect::from_min_max(
            self.min_x().min(other.min_x()),
            self.min_y().min(other.min_y()),
            self.max_x().max(other.max_x()),
            self.max_y().max(other.max_y()),
        )
    }
}

/// Renderer-agnostic vector path command emitted by the Rough.js geometry engine.
#[derive(Debug, Clone, PartialEq)]
pub enum PathCmd {
    MoveTo(Vec2),
    LineTo(Vec2),
    CubicTo { ctrl1: Vec2, ctrl2: Vec2, to: Vec2 },
    Close,
}

/// Deterministic SplitMix64 PRNG so identical element seeds always emit bit-identical geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeededRng {
    state: u64,
}

impl SeededRng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform `f64` in `[0.0, 1.0)`.
    pub fn next_f64(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        (bits as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    /// Uniform `f64` in `[min, max)`.
    pub fn range(&mut self, min: f64, max: f64) -> f64 {
        min + (max - min) * self.next_f64()
    }

    /// Symmetric offset in `[-amplitude, amplitude]`.
    pub fn offset(&mut self, amplitude: f64) -> f64 {
        (self.next_f64() * 2.0 - 1.0) * amplitude
    }
}

fn mix_seed(seed: u64, salt: u64) -> u64 {
    let mut rng = SeededRng::new(seed ^ salt.wrapping_mul(0x517C_C1B7_2722_0A95));
    rng.next_u64()
}

fn emit_rough_line_pass(
    a: Vec2,
    b: Vec2,
    rough_factor: f64,
    rng: &mut SeededRng,
    out: &mut Vec<PathCmd>,
) {
    let delta = b.sub(a);
    let len = delta.length();
    if len <= 1e-6 {
        out.push(PathCmd::MoveTo(a));
        out.push(PathCmd::LineTo(b));
        return;
    }

    let max_endpoint_jitter = (rough_factor * 1.5).min(len * 0.08);
    let max_bow = (rough_factor * (len.min(260.0) * 0.014)).min(rough_factor * 3.8);

    let dir = delta.scale(1.0 / len);
    let normal = dir.perp();

    let start = Vec2::new(
        a.x + rng.offset(max_endpoint_jitter),
        a.y + rng.offset(max_endpoint_jitter),
    );
    let end = Vec2::new(
        b.x + rng.offset(max_endpoint_jitter),
        b.y + rng.offset(max_endpoint_jitter),
    );

    let bow_dir = if rng.next_f64() < 0.5 { 1.0 } else { -1.0 };
    let bow1 = bow_dir * rng.range(0.35, 1.0) * max_bow;
    let bow2 = bow_dir * rng.range(0.25, 0.95) * max_bow;

    let t1 = rng.range(0.28, 0.42);
    let t2 = rng.range(0.58, 0.72);
    let ctrl1 = start
        .lerp(end, t1)
        .add(normal.scale(bow1))
        .add(dir.scale(rng.offset(max_endpoint_jitter * 0.5)));
    let ctrl2 = start
        .lerp(end, t2)
        .add(normal.scale(bow2))
        .add(dir.scale(rng.offset(max_endpoint_jitter * 0.5)));

    out.push(PathCmd::MoveTo(start));
    out.push(PathCmd::CubicTo {
        ctrl1,
        ctrl2,
        to: end,
    });
}

/// Generates a deterministic crisp (`roughness == 0`) or 2-pass bowed hand-drawn line.
pub fn rough_line(a: Vec2, b: Vec2, roughness: u8, seed: u64) -> Vec<PathCmd> {
    if roughness == 0 {
        return vec![PathCmd::MoveTo(a), PathCmd::LineTo(b)];
    }
    let rough_factor = Roughness::from_u8(roughness).as_f64();
    let mut rng = SeededRng::new(seed);
    let mut cmds = Vec::with_capacity(4);
    emit_rough_line_pass(a, b, rough_factor, &mut rng, &mut cmds);
    emit_rough_line_pass(a, b, rough_factor * 0.75, &mut rng, &mut cmds);
    cmds
}

fn emit_crisp_rounded_rect(x: f64, y: f64, w: f64, h: f64, r: f64, out: &mut Vec<PathCmd>) {
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let k = r * KAPPA;
    let x1 = x + w;
    let y1 = y + h;

    out.push(PathCmd::MoveTo(Vec2::new(x + r, y)));
    out.push(PathCmd::LineTo(Vec2::new(x1 - r, y)));
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x1 - r + k, y),
        ctrl2: Vec2::new(x1, y + r - k),
        to: Vec2::new(x1, y + r),
    });
    out.push(PathCmd::LineTo(Vec2::new(x1, y1 - r)));
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x1, y1 - r + k),
        ctrl2: Vec2::new(x1 - r + k, y1),
        to: Vec2::new(x1 - r, y1),
    });
    out.push(PathCmd::LineTo(Vec2::new(x + r, y1)));
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x + r - k, y1),
        ctrl2: Vec2::new(x, y1 - r + k),
        to: Vec2::new(x, y1 - r),
    });
    out.push(PathCmd::LineTo(Vec2::new(x, y + r)));
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x, y + r - k),
        ctrl2: Vec2::new(x + r - k, y),
        to: Vec2::new(x + r, y),
    });
    out.push(PathCmd::Close);
}

fn emit_rough_rounded_rect_pass(
    rect: WorldRect,
    r: f64,
    rough_factor: f64,
    rng: &mut SeededRng,
    out: &mut Vec<PathCmd>,
) {
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let (x, y, w, h) = (rect.x, rect.y, rect.width, rect.height);
    let k = r * KAPPA;
    let j = (rough_factor * 1.15).min(w.min(h) * 0.04);
    let x1 = x + w;
    let y1 = y + h;

    let jit = |pt: Vec2, rng: &mut SeededRng| -> Vec2 {
        Vec2::new(pt.x + rng.offset(j), pt.y + rng.offset(j))
    };

    let p0 = jit(Vec2::new(x + r, y), rng);
    let p1 = jit(Vec2::new(x1 - r, y), rng);
    let p2 = jit(Vec2::new(x1, y + r), rng);
    let p3 = jit(Vec2::new(x1, y1 - r), rng);
    let p4 = jit(Vec2::new(x1 - r, y1), rng);
    let p5 = jit(Vec2::new(x + r, y1), rng);
    let p6 = jit(Vec2::new(x, y1 - r), rng);
    let p7 = jit(Vec2::new(x, y + r), rng);
    let p_end = jit(Vec2::new(x + r, y), rng);

    out.push(PathCmd::MoveTo(p0));
    // Top edge (slightly bowed)
    out.push(PathCmd::CubicTo {
        ctrl1: p0.lerp(p1, 0.35).add(Vec2::new(0.0, rng.offset(j))),
        ctrl2: p0.lerp(p1, 0.65).add(Vec2::new(0.0, rng.offset(j))),
        to: p1,
    });
    // Top-right corner
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x1 - r + k + rng.offset(j * 0.5), y + rng.offset(j * 0.5)),
        ctrl2: Vec2::new(x1 + rng.offset(j * 0.5), y + r - k + rng.offset(j * 0.5)),
        to: p2,
    });
    // Right edge
    out.push(PathCmd::CubicTo {
        ctrl1: p2.lerp(p3, 0.35).add(Vec2::new(rng.offset(j), 0.0)),
        ctrl2: p2.lerp(p3, 0.65).add(Vec2::new(rng.offset(j), 0.0)),
        to: p3,
    });
    // Bottom-right corner
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x1 + rng.offset(j * 0.5), y1 - r + k + rng.offset(j * 0.5)),
        ctrl2: Vec2::new(x1 - r + k + rng.offset(j * 0.5), y1 + rng.offset(j * 0.5)),
        to: p4,
    });
    // Bottom edge
    out.push(PathCmd::CubicTo {
        ctrl1: p4.lerp(p5, 0.35).add(Vec2::new(0.0, rng.offset(j))),
        ctrl2: p4.lerp(p5, 0.65).add(Vec2::new(0.0, rng.offset(j))),
        to: p5,
    });
    // Bottom-left corner
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x + r - k + rng.offset(j * 0.5), y1 + rng.offset(j * 0.5)),
        ctrl2: Vec2::new(x + rng.offset(j * 0.5), y1 - r + k + rng.offset(j * 0.5)),
        to: p6,
    });
    // Left edge
    out.push(PathCmd::CubicTo {
        ctrl1: p6.lerp(p7, 0.35).add(Vec2::new(rng.offset(j), 0.0)),
        ctrl2: p6.lerp(p7, 0.65).add(Vec2::new(rng.offset(j), 0.0)),
        to: p7,
    });
    // Top-left corner
    out.push(PathCmd::CubicTo {
        ctrl1: Vec2::new(x + rng.offset(j * 0.5), y + r - k + rng.offset(j * 0.5)),
        ctrl2: Vec2::new(x + r - k + rng.offset(j * 0.5), y + rng.offset(j * 0.5)),
        to: p_end,
    });
}

/// Generates a crisp or hand-drawn rectangle (sharp or rounded corners).
pub fn rough_rectangle(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    rounded: bool,
    roughness: u8,
    seed: u64,
) -> Vec<PathCmd> {
    let rect = WorldRect::new(x, y, w, h);
    let (rx, ry, rw, rh) = (rect.x, rect.y, rect.width, rect.height);
    let corner_r = if rounded {
        (rw.min(rh) * 0.14).clamp(0.0, 16.0)
    } else {
        0.0
    };

    if corner_r > 0.5 {
        let mut cmds = Vec::with_capacity(20);
        if roughness == 0 {
            emit_crisp_rounded_rect(rx, ry, rw, rh, corner_r, &mut cmds);
        } else {
            let rough_factor = Roughness::from_u8(roughness).as_f64();
            let mut rng = SeededRng::new(seed);
            emit_rough_rounded_rect_pass(
                rect,
                corner_r,
                rough_factor,
                &mut rng,
                &mut cmds,
            );
            emit_rough_rounded_rect_pass(
                rect,
                corner_r,
                rough_factor * 0.72,
                &mut rng,
                &mut cmds,
            );
        }
        return cmds;
    }

    let tl = Vec2::new(rx, ry);
    let tr = Vec2::new(rx + rw, ry);
    let br = Vec2::new(rx + rw, ry + rh);
    let bl = Vec2::new(rx, ry + rh);

    if roughness == 0 {
        return vec![
            PathCmd::MoveTo(tl),
            PathCmd::LineTo(tr),
            PathCmd::LineTo(br),
            PathCmd::LineTo(bl),
            PathCmd::Close,
        ];
    }

    let mut cmds = Vec::with_capacity(16);
    cmds.extend(rough_line(tl, tr, roughness, mix_seed(seed, 1)));
    cmds.extend(rough_line(tr, br, roughness, mix_seed(seed, 2)));
    cmds.extend(rough_line(br, bl, roughness, mix_seed(seed, 3)));
    cmds.extend(rough_line(bl, tl, roughness, mix_seed(seed, 4)));
    cmds
}

/// Generates a crisp or hand-drawn diamond inscribed in `(x, y, w, h)`.
pub fn rough_diamond(x: f64, y: f64, w: f64, h: f64, roughness: u8, seed: u64) -> Vec<PathCmd> {
    let rect = WorldRect::new(x, y, w, h);
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let top = Vec2::new(cx, rect.y);
    let right = Vec2::new(rect.x + rect.width, cy);
    let bottom = Vec2::new(cx, rect.y + rect.height);
    let left = Vec2::new(rect.x, cy);

    if roughness == 0 {
        return vec![
            PathCmd::MoveTo(top),
            PathCmd::LineTo(right),
            PathCmd::LineTo(bottom),
            PathCmd::LineTo(left),
            PathCmd::Close,
        ];
    }

    let mut cmds = Vec::with_capacity(16);
    cmds.extend(rough_line(top, right, roughness, mix_seed(seed, 11)));
    cmds.extend(rough_line(right, bottom, roughness, mix_seed(seed, 12)));
    cmds.extend(rough_line(bottom, left, roughness, mix_seed(seed, 13)));
    cmds.extend(rough_line(left, top, roughness, mix_seed(seed, 14)));
    cmds
}

/// Samples a closed polygon approximation of an ellipse for hachure clipping or hit tests.
pub fn ellipse_polygon(cx: f64, cy: f64, rx: f64, ry: f64, steps: usize) -> Vec<Vec2> {
    let n = steps.max(3);
    let arx = rx.abs();
    let ary = ry.abs();
    (0..n)
        .map(|i| {
            let theta = (i as f64 / n as f64) * 2.0 * PI;
            Vec2::new(cx + arx * theta.cos(), cy + ary * theta.sin())
        })
        .collect()
}

fn emit_rough_ellipse_pass(
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    rough_factor: f64,
    rng: &mut SeededRng,
    out: &mut Vec<PathCmd>,
) {
    let steps: usize = 12;
    let min_r = rx.min(ry);
    let jitter = (rough_factor * 1.4).min(min_r * 0.08);
    let start_angle = rng.range(0.0, 2.0 * PI);
    let overlap = rng.range(0.05, 0.18);

    let mut pts = Vec::with_capacity(steps + 3);
    for i in 0..=steps {
        let frac = i as f64 / steps as f64;
        let theta = start_angle + frac * (2.0 * PI + overlap);
        let r_x = rx + rng.offset(jitter);
        let r_y = ry + rng.offset(jitter);
        pts.push(Vec2::new(
            cx + r_x * theta.cos() + rng.offset(jitter * 0.4),
            cy + r_y * theta.sin() + rng.offset(jitter * 0.4),
        ));
    }

    if pts.len() < 4 {
        return;
    }

    out.push(PathCmd::MoveTo(pts[0]));
    let last_idx = pts.len() - 1;
    for i in 0..last_idx {
        let p0 = if i == 0 { pts[last_idx - 1] } else { pts[i - 1] };
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = if i + 2 <= last_idx {
            pts[i + 2]
        } else {
            pts[1]
        };

        let ctrl1 = Vec2::new(
            p1.x + (p2.x - p0.x) / 6.0,
            p1.y + (p2.y - p0.y) / 6.0,
        );
        let ctrl2 = Vec2::new(
            p2.x - (p3.x - p1.x) / 6.0,
            p2.y - (p3.y - p1.y) / 6.0,
        );
        out.push(PathCmd::CubicTo {
            ctrl1,
            ctrl2,
            to: p2,
        });
    }
}

/// Generates a crisp or 2-pass sketched ellipse centered at `(cx, cy)` with radii `(rx, ry)`.
pub fn rough_ellipse(
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    roughness: u8,
    seed: u64,
) -> Vec<PathCmd> {
    const KAPPA: f64 = 0.552_284_749_830_793_6;
    let arx = rx.abs();
    let ary = ry.abs();

    if roughness == 0 {
        let kx = arx * KAPPA;
        let ky = ary * KAPPA;
        return vec![
            PathCmd::MoveTo(Vec2::new(cx + arx, cy)),
            PathCmd::CubicTo {
                ctrl1: Vec2::new(cx + arx, cy + ky),
                ctrl2: Vec2::new(cx + kx, cy + ary),
                to: Vec2::new(cx, cy + ary),
            },
            PathCmd::CubicTo {
                ctrl1: Vec2::new(cx - kx, cy + ary),
                ctrl2: Vec2::new(cx - arx, cy + ky),
                to: Vec2::new(cx - arx, cy),
            },
            PathCmd::CubicTo {
                ctrl1: Vec2::new(cx - arx, cy - ky),
                ctrl2: Vec2::new(cx - kx, cy - ary),
                to: Vec2::new(cx, cy - ary),
            },
            PathCmd::CubicTo {
                ctrl1: Vec2::new(cx + kx, cy - ary),
                ctrl2: Vec2::new(cx + arx, cy - ky),
                to: Vec2::new(cx + arx, cy),
            },
            PathCmd::Close,
        ];
    }

    let rough_factor = Roughness::from_u8(roughness).as_f64();
    let mut rng = SeededRng::new(seed);
    let mut cmds = Vec::with_capacity(32);
    emit_rough_ellipse_pass(cx, cy, arx, ary, rough_factor, &mut rng, &mut cmds);
    emit_rough_ellipse_pass(cx, cy, arx, ary, rough_factor * 0.78, &mut rng, &mut cmds);
    cmds
}

/// Generates a crisp or sketched polyline through `points`.
pub fn rough_polyline(points: &[Vec2], roughness: u8, seed: u64) -> Vec<PathCmd> {
    if points.len() < 2 {
        return Vec::new();
    }
    if roughness == 0 {
        let mut cmds = Vec::with_capacity(points.len());
        cmds.push(PathCmd::MoveTo(points[0]));
        for &pt in &points[1..] {
            cmds.push(PathCmd::LineTo(pt));
        }
        return cmds;
    }

    let mut cmds = Vec::with_capacity(points.len() * 4);
    for (idx, pair) in points.windows(2).enumerate() {
        cmds.extend(rough_line(
            pair[0],
            pair[1],
            roughness,
            mix_seed(seed, (idx as u64).wrapping_add(100)),
        ));
    }
    cmds
}

fn rotate_pt(pt: Vec2, cos_a: f64, sin_a: f64) -> Vec2 {
    Vec2::new(pt.x * cos_a - pt.y * sin_a, pt.x * sin_a + pt.y * cos_a)
}

fn emit_hachure_pass(
    poly: &[Vec2],
    angle_deg: f64,
    gap: f64,
    roughness: u8,
    seed: u64,
    out: &mut Vec<PathCmd>,
) {
    if poly.len() < 3 {
        return;
    }
    let rad = angle_deg.to_radians();
    let cos_neg = (-rad).cos();
    let sin_neg = (-rad).sin();
    let cos_pos = rad.cos();
    let sin_pos = rad.sin();

    let rotated: Vec<Vec2> = poly
        .iter()
        .map(|&p| rotate_pt(p, cos_neg, sin_neg))
        .collect();

    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in &rotated {
        min_y = min_y.min(p.y);
        max_y = max_y.max(p.y);
    }
    if !min_y.is_finite() || !max_y.is_finite() || (max_y - min_y) < 1e-4 {
        return;
    }

    let step = gap.max(2.0);
    let max_lines = 400usize;
    let rough_factor = Roughness::from_u8(roughness).as_f64();
    let mut rng = SeededRng::new(seed);

    let mut y = min_y + step * 0.5;
    let mut line_count = 0usize;
    let mut intersections = Vec::new();
    while y < max_y && line_count < max_lines {
        intersections.clear();
        for i in 0..rotated.len() {
            let p0 = rotated[i];
            let p1 = rotated[(i + 1) % rotated.len()];
            let crosses = (p0.y <= y && p1.y > y) || (p1.y <= y && p0.y > y);
            if crosses {
                let dy = p1.y - p0.y;
                if dy.abs() > 1e-9 {
                    let t = (y - p0.y) / dy;
                    intersections.push(p0.x + t * (p1.x - p0.x));
                }
            }
        }
        intersections.sort_by(|a, b| a.total_cmp(b));

        for &[x0, x1] in intersections.as_chunks::<2>().0 {
            if (x1 - x0).abs() < 1.0 {
                continue;
            }
            let a = rotate_pt(Vec2::new(x0, y), cos_pos, sin_pos);
            let b = rotate_pt(Vec2::new(x1, y), cos_pos, sin_pos);
            if roughness == 0 {
                out.push(PathCmd::MoveTo(a));
                out.push(PathCmd::LineTo(b));
            } else {
                emit_rough_line_pass(a, b, rough_factor * 0.65, &mut rng, out);
            }
        }

        y += step;
        line_count += 1;
    }
}

/// Generates scanline-clipped parallel hatching (and optional perpendicular cross-hatching)
/// strokes inside any general polygon.
pub fn hachure_fill_polygon(
    poly: &[Vec2],
    angle_deg: f64,
    gap: f64,
    cross_hatch: bool,
    roughness: u8,
    seed: u64,
) -> Vec<PathCmd> {
    let mut cmds = Vec::new();
    emit_hachure_pass(poly, angle_deg, gap, roughness, mix_seed(seed, 501), &mut cmds);
    if cross_hatch {
        emit_hachure_pass(
            poly,
            angle_deg + 90.0,
            gap,
            roughness,
            mix_seed(seed, 502),
            &mut cmds,
        );
    }
    cmds
}

/// Computes arrowhead path commands at `tip` arriving from `from`, plus whether to fill the path.
pub fn arrowhead_paths(
    tip: Vec2,
    from: Vec2,
    style: Arrowhead,
    size: f64,
) -> (Vec<PathCmd>, bool) {
    if style == Arrowhead::None {
        return (Vec::new(), false);
    }
    let dir = tip.sub(from).normalized();
    if dir.length() <= 1e-6 {
        return (Vec::new(), false);
    }
    let sz = size.max(4.0);
    let back = dir.scale(-1.0);
    let perp = dir.perp();

    match style {
        Arrowhead::None => (Vec::new(), false),
        Arrowhead::Arrow => {
            let spread = 28.0_f64.to_radians();
            let c = spread.cos() * sz;
            let s = spread.sin() * sz;
            let left = tip.add(back.scale(c)).add(perp.scale(s));
            let right = tip.add(back.scale(c)).add(perp.scale(-s));
            (
                vec![
                    PathCmd::MoveTo(left),
                    PathCmd::LineTo(tip),
                    PathCmd::LineTo(right),
                ],
                false,
            )
        }
        Arrowhead::Triangle => {
            let spread = 25.0_f64.to_radians();
            let c = spread.cos() * sz;
            let s = spread.sin() * sz;
            let left = tip.add(back.scale(c)).add(perp.scale(s));
            let right = tip.add(back.scale(c)).add(perp.scale(-s));
            (
                vec![
                    PathCmd::MoveTo(tip),
                    PathCmd::LineTo(left),
                    PathCmd::LineTo(right),
                    PathCmd::Close,
                ],
                true,
            )
        }
        Arrowhead::Dot => {
            let r = sz * 0.34;
            let center = tip.add(back.scale(r));
            (rough_ellipse(center.x, center.y, r, r, 0, 0), true)
        }
        Arrowhead::Bar => {
            let half = sz * 0.5;
            let a = tip.add(perp.scale(half));
            let b = tip.add(perp.scale(-half));
            (vec![PathCmd::MoveTo(a), PathCmd::LineTo(b)], false)
        }
    }
}

/// Reduces freedraw point density while preserving stroke endpoints.
pub fn simplify_freedraw_points(points: &[[f64; 2]], min_dist: f64) -> Vec<[f64; 2]> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let min_sq = min_dist.max(0.0).powi(2);
    let mut out = Vec::with_capacity(points.len());
    out.push(points[0]);
    let mut last = points[0];
    for &pt in &points[1..points.len() - 1] {
        let dx = pt[0] - last[0];
        let dy = pt[1] - last[1];
        if dx * dx + dy * dy >= min_sq {
            out.push(pt);
            last = pt;
        }
    }
    if let Some(&end) = points.last() {
        let dx = end[0] - last[0];
        let dy = end[1] - last[1];
        if dx * dx + dy * dy > 1e-9 || out.len() == 1 {
            out.push(end);
        }
    }
    out
}

// ============================================================================
// 3. Spatial Camera, Hit-Testing, Resize Handles, Arrow Binding & Undo/Redo
// ============================================================================

/// Infinite-canvas 2D pan/zoom camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera2D {
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
        }
    }
}

impl Camera2D {
    pub fn new(x: f64, y: f64, zoom: f64) -> Self {
        Self {
            x,
            y,
            zoom: zoom.clamp(MIN_CAMERA_ZOOM, MAX_CAMERA_ZOOM),
        }
    }

    pub fn world_to_screen(&self, pt: Vec2) -> Vec2 {
        Vec2::new((pt.x - self.x) * self.zoom, (pt.y - self.y) * self.zoom)
    }

    pub fn screen_to_world(&self, pt: Vec2) -> Vec2 {
        let z = self.zoom.max(MIN_CAMERA_ZOOM);
        Vec2::new(pt.x / z + self.x, pt.y / z + self.y)
    }

    /// Zooms toward `screen_pt`, keeping the world point under `screen_pt` stationary.
    pub fn zoom_at(&mut self, screen_pt: Vec2, new_zoom: f64) {
        let clamped = new_zoom.clamp(MIN_CAMERA_ZOOM, MAX_CAMERA_ZOOM);
        let anchor_world = self.screen_to_world(screen_pt);
        self.zoom = clamped;
        self.x = anchor_world.x - screen_pt.x / clamped;
        self.y = anchor_world.y - screen_pt.y / clamped;
    }

    pub fn visible_world_rect(&self, viewport_w: f64, viewport_h: f64) -> WorldRect {
        let z = self.zoom.max(MIN_CAMERA_ZOOM);
        WorldRect {
            x: self.x,
            y: self.y,
            width: viewport_w.max(0.0) / z,
            height: viewport_h.max(0.0) / z,
        }
    }

    /// Fits all non-deleted `elements` inside `(viewport_w, viewport_h)` with `padding` screen px.
    pub fn fit_elements(
        &mut self,
        elements: &[WhiteboardElement],
        viewport_w: f64,
        viewport_h: f64,
        padding: f64,
    ) {
        let Some(bounds) = all_elements_bounds(elements) else {
            *self = Self::default();
            return;
        };
        let avail_w = (viewport_w - padding * 2.0).max(32.0);
        let avail_h = (viewport_h - padding * 2.0).max(32.0);
        let bw = bounds.width.max(1.0);
        let bh = bounds.height.max(1.0);
        let zoom = (avail_w / bw)
            .min(avail_h / bh)
            .clamp(MIN_CAMERA_ZOOM, 2.0);
        self.zoom = zoom;
        let center = bounds.center();
        self.x = center.x - (viewport_w * 0.5) / zoom;
        self.y = center.y - (viewport_h * 0.5) / zoom;
    }
}

fn all_elements_bounds(elements: &[WhiteboardElement]) -> Option<WorldRect> {
    let mut acc: Option<WorldRect> = None;
    for el in elements.iter().filter(|e| !e.is_deleted) {
        let b = el.world_bounds();
        acc = Some(match acc {
            Some(prev) => prev.union(b),
            None => b,
        });
    }
    acc
}

/// 8-point selection resize handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResizeHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

/// Computes the union world bounding box for the given `selected` element IDs.
pub fn selection_bounds(
    elements: &[WhiteboardElement],
    selected: &[String],
) -> Option<WorldRect> {
    if selected.is_empty() {
        return None;
    }
    let selected_set: HashSet<&str> = selected.iter().map(String::as_str).collect();
    let mut acc: Option<WorldRect> = None;
    for el in elements {
        if el.is_deleted || !selected_set.contains(el.id.as_str()) {
            continue;
        }
        let b = el.world_bounds();
        acc = Some(match acc {
            Some(prev) => prev.union(b),
            None => b,
        });
    }
    acc
}

/// Returns the 8 world-space resize handle anchor points for `bounds`.
pub fn resize_handle_positions(bounds: WorldRect) -> [(ResizeHandle, Vec2); 8] {
    let x0 = bounds.min_x();
    let x1 = bounds.max_x();
    let xm = (x0 + x1) * 0.5;
    let y0 = bounds.min_y();
    let y1 = bounds.max_y();
    let ym = (y0 + y1) * 0.5;
    [
        (ResizeHandle::Nw, Vec2::new(x0, y0)),
        (ResizeHandle::N, Vec2::new(xm, y0)),
        (ResizeHandle::Ne, Vec2::new(x1, y0)),
        (ResizeHandle::E, Vec2::new(x1, ym)),
        (ResizeHandle::Se, Vec2::new(x1, y1)),
        (ResizeHandle::S, Vec2::new(xm, y1)),
        (ResizeHandle::Sw, Vec2::new(x0, y1)),
        (ResizeHandle::W, Vec2::new(x0, ym)),
    ]
}

/// Hit-tests the 8 resize handles of `bounds` within `tolerance_world`.
pub fn hit_test_resize_handle(
    bounds: WorldRect,
    world_pt: Vec2,
    tolerance_world: f64,
) -> Option<ResizeHandle> {
    let tol = tolerance_world.max(0.0);
    let mut best: Option<(ResizeHandle, f64)> = None;
    for (handle, pos) in resize_handle_positions(bounds) {
        let dist = world_pt.distance_to(pos);
        if dist <= tol && best.is_none_or(|(_, prev)| dist < prev) {
            best = Some((handle, dist));
        }
    }
    best.map(|(h, _)| h)
}

fn point_to_segment_distance(pt: Vec2, a: Vec2, b: Vec2) -> f64 {
    let ab = b.sub(a);
    let len_sq = ab.dot(ab);
    if len_sq <= 1e-12 {
        return pt.distance_to(a);
    }
    let t = (pt.sub(a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a.add(ab.scale(t));
    pt.distance_to(proj)
}

fn element_contains_point(el: &WhiteboardElement, world_pt: Vec2, tolerance_world: f64) -> bool {
    let tol = tolerance_world.max(0.0);
    let bounds = el.world_bounds();

    match el.kind {
        WhiteboardElementKind::Arrow
        | WhiteboardElementKind::Line
        | WhiteboardElementKind::Freedraw => {
            let pts = el.world_points();
            if pts.is_empty() {
                return false;
            }
            let hit_tol = tol + (el.stroke_width * 0.5).max(1.0);
            if pts.len() == 1 {
                return world_pt.distance_to(pts[0]) <= hit_tol;
            }
            if !bounds.expanded(hit_tol).contains_point(world_pt) {
                return false;
            }
            pts.windows(2)
                .any(|seg| point_to_segment_distance(world_pt, seg[0], seg[1]) <= hit_tol)
        }
        WhiteboardElementKind::Diamond => {
            let rx = (bounds.width * 0.5).max(1.0);
            let ry = (bounds.height * 0.5).max(1.0);
            let c = bounds.center();
            let dx = (world_pt.x - c.x).abs();
            let dy = (world_pt.y - c.y).abs();
            let norm = dx / (rx + tol) + dy / (ry + tol);
            norm <= 1.0
        }
        WhiteboardElementKind::Ellipse => {
            let rx = (bounds.width * 0.5).max(1.0) + tol;
            let ry = (bounds.height * 0.5).max(1.0) + tol;
            let c = bounds.center();
            let nx = (world_pt.x - c.x) / rx;
            let ny = (world_pt.y - c.y) / ry;
            nx * nx + ny * ny <= 1.0
        }
        WhiteboardElementKind::Frame => {
            let border_tol = tol.max(8.0);
            let outer = bounds.expanded(border_tol);
            if !outer.contains_point(world_pt) {
                // Also allow clicking a title tab sitting slightly above top-left
                let title_rect = WorldRect::from_min_max(
                    bounds.min_x(),
                    bounds.min_y() - 28.0,
                    bounds.max_x(),
                    bounds.min_y() + 28.0,
                );
                return title_rect.contains_point(world_pt);
            }
            let inner = WorldRect::from_min_max(
                bounds.min_x() + border_tol,
                bounds.min_y() + 28.0,
                (bounds.max_x() - border_tol).max(bounds.min_x() + border_tol),
                (bounds.max_y() - border_tol).max(bounds.min_y() + 28.0),
            );
            !inner.contains_point(world_pt)
        }
        WhiteboardElementKind::Rectangle
        | WhiteboardElementKind::StickyNote
        | WhiteboardElementKind::Text => bounds.expanded(tol).contains_point(world_pt),
    }
}

/// Hit-tests all non-deleted elements in reverse z-order (top-most first).
pub fn hit_test_element(
    elements: &[WhiteboardElement],
    world_pt: Vec2,
    tolerance_world: f64,
) -> Option<String> {
    for el in elements.iter().rev() {
        if el.is_deleted {
            continue;
        }
        if element_contains_point(el, world_pt, tolerance_world) {
            return Some(el.id.clone());
        }
    }
    None
}

/// Returns IDs of all non-deleted elements whose bounding boxes intersect `marquee`.
pub fn elements_in_marquee(elements: &[WhiteboardElement], marquee: WorldRect) -> Vec<String> {
    elements
        .iter()
        .filter(|el| !el.is_deleted && el.world_bounds().intersects(marquee))
        .map(|el| el.id.clone())
        .collect()
}

/// Computes the perimeter anchor point on `el` facing `target`, offset outward by `gap`.
pub fn perimeter_anchor(el: &WhiteboardElement, target: Vec2, gap: f64) -> Vec2 {
    let bounds = el.world_bounds();
    let center = bounds.center();
    let rx = (bounds.width * 0.5).max(1.0);
    let ry = (bounds.height * 0.5).max(1.0);
    let delta = target.sub(center);
    let len = delta.length();
    if len <= 1e-6 {
        return Vec2::new(bounds.max_x() + gap, center.y);
    }
    let dir = delta.scale(1.0 / len);

    let dist_to_border = match el.kind {
        WhiteboardElementKind::Ellipse => {
            let denom = (dir.x / rx).hypot(dir.y / ry);
            if denom <= 1e-9 { rx } else { 1.0 / denom }
        }
        WhiteboardElementKind::Diamond => {
            let denom = dir.x.abs() / rx + dir.y.abs() / ry;
            if denom <= 1e-9 { rx } else { 1.0 / denom }
        }
        _ => {
            let tx = if dir.x.abs() > 1e-9 {
                rx / dir.x.abs()
            } else {
                f64::INFINITY
            };
            let ty = if dir.y.abs() > 1e-9 {
                ry / dir.y.abs()
            } else {
                f64::INFINITY
            };
            tx.min(ty)
        }
    };

    center.add(dir.scale(dist_to_border + gap))
}

/// Finds the closest bindable shape near `world_pt` (within `snap_dist`) and returns its
/// `(element_id, perimeter_anchor)`.
pub fn find_snap_target(
    elements: &[WhiteboardElement],
    world_pt: Vec2,
    exclude_id: Option<&str>,
    snap_dist: f64,
) -> Option<(String, Vec2)> {
    let dist_limit = snap_dist.max(0.0);
    let mut best: Option<(String, Vec2, f64)> = None;
    for el in elements.iter().rev() {
        if el.is_deleted || !el.kind.is_bindable_shape() {
            continue;
        }
        if exclude_id.is_some_and(|ex| ex == el.id) {
            continue;
        }
        let bounds = el.world_bounds();
        if !bounds.expanded(dist_limit).contains_point(world_pt) {
            continue;
        }
        let anchor = perimeter_anchor(el, world_pt, default_arrow_gap());
        let d = if bounds.contains_point(world_pt) {
            0.0
        } else {
            world_pt.distance_to(anchor)
        };
        if d <= dist_limit && best.as_ref().is_none_or(|(_, _, prev)| d < *prev) {
            best = Some((el.id.clone(), anchor, d));
        }
    }
    best.map(|(id, anchor, _)| (id, anchor))
}

/// Recomputes start/end coordinates of all arrows & lines bound to shapes whenever shapes move or resize.
pub fn recompute_bound_arrows(elements: &mut [WhiteboardElement]) {
    let lookup: HashMap<String, WhiteboardElement> = elements
        .iter()
        .filter(|el| !el.is_deleted)
        .map(|el| (el.id.clone(), el.clone()))
        .collect();

    for el in elements.iter_mut() {
        if el.is_deleted
            || !matches!(
                el.kind,
                WhiteboardElementKind::Arrow | WhiteboardElementKind::Line
            )
        {
            continue;
        }
        if el.start_binding.is_none() && el.end_binding.is_none() {
            continue;
        }
        if el.points.len() < 2 {
            continue;
        }

        let mut world_pts = el.world_points();
        let last_idx = world_pts.len() - 1;

        let start_shape = el
            .start_binding
            .as_ref()
            .and_then(|b| lookup.get(&b.element_id).map(|s| (s, b.gap)));
        let end_shape = el
            .end_binding
            .as_ref()
            .and_then(|b| lookup.get(&b.element_id).map(|s| (s, b.gap)));

        let start_target = if world_pts.len() > 2 {
            world_pts[1]
        } else if let Some((es, _)) = end_shape {
            es.world_bounds().center()
        } else {
            world_pts[last_idx]
        };

        let end_target = if world_pts.len() > 2 {
            world_pts[last_idx - 1]
        } else if let Some((ss, _)) = start_shape {
            ss.world_bounds().center()
        } else {
            world_pts[0]
        };

        if let Some((ss, gap)) = start_shape {
            world_pts[0] = perimeter_anchor(ss, start_target, gap);
        }
        if let Some((es, gap)) = end_shape {
            world_pts[last_idx] = perimeter_anchor(es, end_target, gap);
        }

        let origin = world_pts[0];
        el.x = origin.x;
        el.y = origin.y;
        el.points = world_pts
            .into_iter()
            .map(|p| [p.x - origin.x, p.y - origin.y])
            .collect();
        el.sync_bounds_from_points();
    }
}

/// Bounded snapshot undo/redo history for whiteboard elements.
#[derive(Debug, Clone)]
pub struct WhiteboardHistory {
    max_entries: usize,
    undo_stack: Vec<Vec<WhiteboardElement>>,
    redo_stack: Vec<Vec<WhiteboardElement>>,
}

impl Default for WhiteboardHistory {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY_MAX_ENTRIES)
    }
}

impl WhiteboardHistory {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn push(&mut self, elements: Vec<WhiteboardElement>) {
        self.redo_stack.clear();
        self.undo_stack.push(elements);
        if self.undo_stack.len() > self.max_entries {
            let overflow = self.undo_stack.len() - self.max_entries;
            self.undo_stack.drain(0..overflow);
        }
    }

    pub fn undo(&mut self, current: &mut Vec<WhiteboardElement>) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let snapshot = std::mem::replace(current, prev);
        self.redo_stack.push(snapshot);
        if self.redo_stack.len() > self.max_entries {
            let overflow = self.redo_stack.len() - self.max_entries;
            self.redo_stack.drain(0..overflow);
        }
        true
    }

    pub fn redo(&mut self, current: &mut Vec<WhiteboardElement>) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let snapshot = std::mem::replace(current, next);
        self.undo_stack.push(snapshot);
        if self.undo_stack.len() > self.max_entries {
            let overflow = self.undo_stack.len() - self.max_entries;
            self.undo_stack.drain(0..overflow);
        }
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

// ============================================================================
// 4. Workspace `.excalidraw` Board Storage & Starter Templates
// ============================================================================

/// Summary metadata for a discovered `.excalidraw` whiteboard file in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhiteboardSummary {
    pub name: String,
    pub path: PathBuf,
    pub element_count: usize,
    pub modified_ms: u64,
}

/// Starter templates for creating new boards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WhiteboardTemplate {
    #[default]
    Blank,
    SystemArchitecture,
    UserFlow,
    BrainstormStickies,
}

impl WhiteboardTemplate {
    pub const ALL: &'static [WhiteboardTemplate] = &[
        Self::Blank,
        Self::SystemArchitecture,
        Self::UserFlow,
        Self::BrainstormStickies,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Blank => "Blank Canvas",
            Self::SystemArchitecture => "System Architecture",
            Self::UserFlow => "User Flow",
            Self::BrainstormStickies => "Brainstorm Stickies",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Blank => "Empty infinite canvas ready for sketching.",
            Self::SystemArchitecture => {
                "Layered edge, service, and data tiers with frames and bound arrows."
            }
            Self::UserFlow => "Decision-driven onboarding flow with branching arrows.",
            Self::BrainstormStickies => {
                "Three framed columns filled with pastel sticky notes for ideation."
            }
        }
    }

    pub fn build_document(self) -> WhiteboardDocument {
        let mut doc = WhiteboardDocument::new();
        match self {
            Self::Blank => {}
            Self::SystemArchitecture => {
                let mut elements = Vec::new();
                // Frames first so they sit cleanly behind shapes
                elements.push(WhiteboardElement::new_frame(
                    40.0,
                    40.0,
                    240.0,
                    300.0,
                    "Edge & Clients",
                ));
                elements.push(WhiteboardElement::new_frame(
                    330.0,
                    40.0,
                    260.0,
                    300.0,
                    "Core Services",
                ));
                elements.push(WhiteboardElement::new_frame(
                    640.0,
                    40.0,
                    240.0,
                    300.0,
                    "Data & Cache",
                ));

                let web = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    70.0,
                    90.0,
                    180.0,
                    72.0,
                    "#1971c2",
                    "#d0ebff",
                    "Web / Desktop App",
                );
                let gw = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    70.0,
                    215.0,
                    180.0,
                    72.0,
                    "#6741d9",
                    "#e5dbff",
                    "API Gateway",
                );
                let api = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    365.0,
                    90.0,
                    190.0,
                    72.0,
                    "#2f9e44",
                    "#d3f9d8",
                    "Core API Service",
                );
                let worker = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    365.0,
                    215.0,
                    190.0,
                    72.0,
                    "#e8590c",
                    "#ffe8cc",
                    "Async Worker Queue",
                );
                let db = styled_shape(
                    WhiteboardElementKind::Ellipse,
                    670.0,
                    86.0,
                    180.0,
                    80.0,
                    "#0b7285",
                    "#c5f6fa",
                    "Primary Postgres",
                );
                let cache = styled_shape(
                    WhiteboardElementKind::Diamond,
                    675.0,
                    205.0,
                    170.0,
                    95.0,
                    "#c92a2a",
                    "#ffe3e3",
                    "Redis Cache",
                );

                let a1 = bound_arrow(&web, &gw, Some("HTTPS"), StrokeStyle::Solid, 2.0);
                let a2 = bound_arrow(&gw, &api, Some("gRPC"), StrokeStyle::Solid, 2.0);
                let a3 = bound_arrow(&api, &worker, Some("Events"), StrokeStyle::Dashed, 2.0);
                let a4 = bound_arrow(&api, &db, Some("SQL"), StrokeStyle::Solid, 2.0);
                let a5 = bound_arrow(&api, &cache, Some("Read-thru"), StrokeStyle::Dashed, 2.0);
                let a6 = bound_arrow(&worker, &db, Some("Write"), StrokeStyle::Solid, 2.0);

                elements.extend([web, gw, api, worker, db, cache, a1, a2, a3, a4, a5, a6]);
                recompute_bound_arrows(&mut elements);
                doc.elements = elements;
            }
            Self::UserFlow => {
                let mut elements = Vec::new();
                let start = styled_shape(
                    WhiteboardElementKind::Ellipse,
                    60.0,
                    160.0,
                    140.0,
                    68.0,
                    "#2f9e44",
                    "#d3f9d8",
                    "Landing Page",
                );
                let signup = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    260.0,
                    160.0,
                    170.0,
                    68.0,
                    "#1971c2",
                    "#d0ebff",
                    "Create Account",
                );
                let verify = styled_shape(
                    WhiteboardElementKind::Diamond,
                    490.0,
                    138.0,
                    160.0,
                    112.0,
                    "#e67700",
                    "#fff3bf",
                    "Email Verified?",
                );
                let onboard = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    720.0,
                    80.0,
                    180.0,
                    68.0,
                    "#6741d9",
                    "#e5dbff",
                    "Workspace Setup",
                );
                let resend = styled_shape(
                    WhiteboardElementKind::Rectangle,
                    720.0,
                    245.0,
                    180.0,
                    68.0,
                    "#c92a2a",
                    "#ffe3e3",
                    "Resend Magic Link",
                );
                let dash = styled_shape(
                    WhiteboardElementKind::Ellipse,
                    970.0,
                    80.0,
                    160.0,
                    68.0,
                    "#0b7285",
                    "#c5f6fa",
                    "Active Dashboard",
                );

                let e1 = bound_arrow(&start, &signup, Some("CTA"), StrokeStyle::Solid, 2.0);
                let e2 = bound_arrow(&signup, &verify, None, StrokeStyle::Solid, 2.0);
                let e3 = bound_arrow(&verify, &onboard, Some("Yes"), StrokeStyle::Solid, 2.0);
                let e4 = bound_arrow(&verify, &resend, Some("No"), StrokeStyle::Dashed, 2.0);
                let e5 = bound_arrow(&onboard, &dash, Some("Ready"), StrokeStyle::Solid, 2.0);

                elements.extend([start, signup, verify, onboard, resend, dash, e1, e2, e3, e4, e5]);
                recompute_bound_arrows(&mut elements);
                doc.elements = elements;
            }
            Self::BrainstormStickies => {
                let mut elements = Vec::new();
                elements.push(WhiteboardElement::new_frame(
                    40.0, 40.0, 250.0, 390.0, "Ideas",
                ));
                elements.push(WhiteboardElement::new_frame(
                    330.0,
                    40.0,
                    250.0,
                    390.0,
                    "In Exploration",
                ));
                elements.push(WhiteboardElement::new_frame(
                    620.0,
                    40.0,
                    250.0,
                    390.0,
                    "Next Steps",
                ));

                let mut s1 = WhiteboardElement::new_sticky(
                    65.0,
                    85.0,
                    200.0,
                    120.0,
                    "Sketch architecture right next to terminals",
                );
                s1.background_color = "#fff3bf".to_string();
                s1.stroke_color = "#e09f1f".to_string();

                let mut s2 = WhiteboardElement::new_sticky(
                    65.0,
                    235.0,
                    200.0,
                    120.0,
                    "Generate diagrams directly from codebase via Emu",
                );
                s2.background_color = "#d3f9d8".to_string();
                s2.stroke_color = "#2f9e44".to_string();

                let mut s3 = WhiteboardElement::new_sticky(
                    355.0,
                    85.0,
                    200.0,
                    120.0,
                    "Keep 100% compatible .excalidraw v2 files in git",
                );
                s3.background_color = "#e5dbff".to_string();
                s3.stroke_color = "#6741d9".to_string();

                let mut s4 = WhiteboardElement::new_sticky(
                    355.0,
                    235.0,
                    200.0,
                    120.0,
                    "Export crisp sketchy SVGs for PRs & RFCs",
                );
                s4.background_color = "#ffe8cc".to_string();
                s4.stroke_color = "#e8590c".to_string();

                let mut s5 = WhiteboardElement::new_sticky(
                    645.0,
                    85.0,
                    200.0,
                    120.0,
                    "Ship interactive infinite canvas + toolbar",
                );
                s5.background_color = "#d0ebff".to_string();
                s5.stroke_color = "#1971c2".to_string();

                let link = bound_arrow(&s3, &s5, Some("Prioritize"), StrokeStyle::Solid, 2.0);
                elements.extend([s1, s2, s3, s4, s5, link]);
                recompute_bound_arrows(&mut elements);
                doc.elements = elements;
            }
        }
        doc
    }
}

#[allow(clippy::too_many_arguments)]
fn styled_shape(
    kind: WhiteboardElementKind,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    stroke_color: &str,
    background_color: &str,
    label: &str,
) -> WhiteboardElement {
    let mut el = WhiteboardElement::new_shape(kind, x, y, width, height);
    el.stroke_color = stroke_color.to_string();
    el.background_color = background_color.to_string();
    el.fill_style = FillStyle::Hachure;
    el.text = Some(label.to_string());
    el.font_size = 16.0;
    el
}

fn bound_arrow(
    from: &WhiteboardElement,
    to: &WhiteboardElement,
    label: Option<&str>,
    stroke_style: StrokeStyle,
    stroke_width: f64,
) -> WhiteboardElement {
    let mut arrow = WhiteboardElement::new_connector(
        WhiteboardElementKind::Arrow,
        from.world_bounds().center(),
        to.world_bounds().center(),
    );
    arrow.start_binding = Some(ArrowBinding::new(from.id.clone(), 0.0, 6.0));
    arrow.end_binding = Some(ArrowBinding::new(to.id.clone(), 0.0, 6.0));
    arrow.stroke_style = stroke_style;
    arrow.stroke_width = stroke_width;
    arrow.text = label.map(str::to_string);
    arrow.font_size = 14.0;
    arrow
}

/// Default workspace directory storing project `.excalidraw` whiteboards.
pub fn whiteboards_dir(workspace_dir: &Path) -> PathBuf {
    workspace_dir.join(".term-emu").join("whiteboards")
}

fn file_modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn scan_excalidraw_dir(
    dir: &Path,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<WhiteboardSummary>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_excalidraw = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("excalidraw"));
        if !is_excalidraw {
            continue;
        }
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical) {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled")
            .to_string();
        let element_count = load_whiteboard(&path)
            .map(|doc| doc.active_element_count())
            .unwrap_or(0);
        let modified_ms = file_modified_ms(&path);
        out.push(WhiteboardSummary {
            name,
            path,
            element_count,
            modified_ms,
        });
    }
}

/// Scans `.term-emu/whiteboards/*.excalidraw` and top-level `<workspace>/*.excalidraw`,
/// sorted by most recently modified first.
pub fn list_whiteboards(workspace_dir: &Path) -> Vec<WhiteboardSummary> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    scan_excalidraw_dir(&whiteboards_dir(workspace_dir), &mut seen, &mut out);
    scan_excalidraw_dir(workspace_dir, &mut seen, &mut out);
    out.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Loads a `.excalidraw` document from `path` (bounded to <= 4 MiB).
pub fn load_whiteboard(path: &Path) -> Result<WhiteboardDocument> {
    let meta = fs::metadata(path)
        .with_context(|| format!("failed to stat whiteboard {}", path.display()))?;
    if meta.len() > MAX_WHITEBOARD_FILE_BYTES {
        return Err(anyhow!(
            "whiteboard file {} exceeds 4 MiB limit ({} bytes)",
            path.display(),
            meta.len()
        ));
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read whiteboard {}", path.display()))?;
    let doc: WhiteboardDocument = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse whiteboard JSON {}", path.display()))?;
    Ok(doc)
}

/// Atomically writes a `.excalidraw` document to `path` via sibling temp file + rename.
pub fn save_whiteboard(path: &Path, doc: &WhiteboardDocument) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("whiteboard path {} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create whiteboard dir {}", parent.display()))?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("board.excalidraw");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));
    let json = serde_json::to_string_pretty(doc).context("failed to serialize whiteboard")?;
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write temp whiteboard {}", tmp_path.display()))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("failed to rename whiteboard into {}", path.display()));
    }
    Ok(())
}

fn sanitize_board_slug(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == ' ' || ch == '-' || ch == '_') && !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "untitled-board".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

/// Creates a new `.excalidraw` file inside `<workspace>/.term-emu/whiteboards/` using `template`.
pub fn create_whiteboard_file(
    workspace_dir: &Path,
    title: &str,
    template: WhiteboardTemplate,
) -> Result<(PathBuf, WhiteboardDocument)> {
    let dir = whiteboards_dir(workspace_dir);
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create whiteboards dir {}", dir.display()))?;
    let canonical_dir = fs::canonicalize(&dir)
        .with_context(|| format!("failed to canonicalize whiteboards dir {}", dir.display()))?;

    let slug = sanitize_board_slug(title);
    let mut candidate = canonical_dir.join(format!("{slug}.excalidraw"));
    let mut suffix = 2u32;
    while candidate.exists() {
        candidate = canonical_dir.join(format!("{slug}-{suffix}.excalidraw"));
        suffix = suffix.saturating_add(1);
    }

    if candidate.parent() != Some(canonical_dir.as_path()) {
        return Err(anyhow!("refusing to create whiteboard outside whiteboards dir"));
    }

    let doc = template.build_document();
    save_whiteboard(&candidate, &doc)?;
    Ok((candidate, doc))
}

/// Safely deletes a `.excalidraw` file after verifying containment inside the workspace or
/// `.term-emu/whiteboards/` directory.
pub fn delete_whiteboard_file(workspace_dir: &Path, path: &Path) -> Result<()> {
    let is_excalidraw = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("excalidraw"));
    if !is_excalidraw {
        return Err(anyhow!(
            "refusing to delete non-.excalidraw path {}",
            path.display()
        ));
    }

    let canonical_target = fs::canonicalize(path)
        .with_context(|| format!("failed to resolve whiteboard path {}", path.display()))?;
    if !canonical_target.is_file() {
        return Err(anyhow!("whiteboard target {} is not a file", path.display()));
    }

    let canonical_ws = fs::canonicalize(workspace_dir)
        .with_context(|| format!("failed to resolve workspace {}", workspace_dir.display()))?;
    let boards_dir = whiteboards_dir(workspace_dir);
    let in_boards_dir = fs::canonicalize(&boards_dir)
        .ok()
        .is_some_and(|canon_boards| canonical_target.starts_with(&canon_boards));
    let in_workspace_root = canonical_target.parent() == Some(canonical_ws.as_path());

    if !in_boards_dir && !in_workspace_root {
        return Err(anyhow!(
            "refusing to delete whiteboard outside workspace: {}",
            path.display()
        ));
    }

    fs::remove_file(&canonical_target)
        .with_context(|| format!("failed to remove whiteboard {}", canonical_target.display()))?;
    Ok(())
}

// ============================================================================
// 5. High-Fidelity SVG Export & Mermaid / Pi Diagram Compiler
// ============================================================================

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn path_cmds_to_svg_d(cmds: &[PathCmd]) -> String {
    let mut d = String::with_capacity(cmds.len() * 24);
    for cmd in cmds {
        match *cmd {
            PathCmd::MoveTo(p) => {
                let _ = write!(d, "M {:.2} {:.2} ", p.x, p.y);
            }
            PathCmd::LineTo(p) => {
                let _ = write!(d, "L {:.2} {:.2} ", p.x, p.y);
            }
            PathCmd::CubicTo { ctrl1, ctrl2, to } => {
                let _ = write!(
                    d,
                    "C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2} ",
                    ctrl1.x, ctrl1.y, ctrl2.x, ctrl2.y, to.x, to.y
                );
            }
            PathCmd::Close => {
                d.push_str("Z ");
            }
        }
    }
    d.trim_end().to_string()
}

fn svg_dash_attr(style: StrokeStyle) -> &'static str {
    match style {
        StrokeStyle::Solid => "",
        StrokeStyle::Dashed => r#" stroke-dasharray="10 6""#,
        StrokeStyle::Dotted => r#" stroke-dasharray="2 6""#,
    }
}

fn resolve_svg_stroke(color: &str, dark_mode: bool) -> String {
    let trimmed = color.trim();
    if dark_mode && trimmed.eq_ignore_ascii_case("#1e1e1e") {
        "#e9ecef".to_string()
    } else if trimmed.is_empty() {
        if dark_mode {
            "#e9ecef".to_string()
        } else {
            "#1e1e1e".to_string()
        }
    } else {
        trimmed.to_string()
    }
}

fn shape_fill_polygon(el: &WhiteboardElement) -> Option<Vec<Vec2>> {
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

/// Exports a standalone, high-fidelity SVG with sketchy Rough.js paths, hachure fills,
/// arrowheads, and XML-escaped text labels.
pub fn export_whiteboard_svg(doc: &WhiteboardDocument, dark_mode: bool) -> String {
    let padding = 48.0;
    let view_box = match all_elements_bounds(&doc.elements) {
        Some(bounds) => bounds.expanded(padding),
        None => WorldRect::new(0.0, 0.0, 800.0, 600.0),
    };
    let vw = view_box.width.max(100.0);
    let vh = view_box.height.max(100.0);

    let bg_color = doc
        .app_state
        .view_background_color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if dark_mode { "#121218" } else { "#ffffff" });

    let mut svg = String::with_capacity(2048);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{:.2} {:.2} {:.2} {:.2}" width="{:.0}" height="{:.0}">"#,
        view_box.x, view_box.y, vw, vh, vw, vh
    );
    let _ = writeln!(
        svg,
        r#"  <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" fill="{}" />"#,
        view_box.x,
        view_box.y,
        vw,
        vh,
        escape_xml(bg_color)
    );

    for el in doc.elements.iter().filter(|e| !e.is_deleted) {
        let opacity = (f64::from(el.opacity.min(100)) / 100.0).clamp(0.0, 1.0);
        let stroke = resolve_svg_stroke(&el.stroke_color, dark_mode);
        let stroke_esc = escape_xml(&stroke);
        let dash = svg_dash_attr(el.stroke_style);
        let sw = el.stroke_width.max(0.5);
        let has_fill = !el.background_color.trim().is_empty()
            && !el.background_color.eq_ignore_ascii_case("transparent")
            && el.fill_style != FillStyle::None;
        let bg_esc = escape_xml(el.background_color.trim());

        let _ = writeln!(svg, r#"  <g opacity="{:.2}">"#, opacity);

        // 1. Interior fill (Solid or Hachure / CrossHatch)
        if has_fill {
            let b = el.world_bounds();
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
                    if !fill_cmds.is_empty() {
                        let _ = writeln!(
                            svg,
                            r#"    <path d="{}" fill="{}" stroke="none" />"#,
                            path_cmds_to_svg_d(&fill_cmds),
                            bg_esc
                        );
                    }
                }
                FillStyle::Hachure | FillStyle::CrossHatch => {
                    if let Some(poly) = shape_fill_polygon(el) {
                        let cross = el.fill_style == FillStyle::CrossHatch;
                        let gap = (sw * 4.5).max(8.0);
                        let hachure = hachure_fill_polygon(
                            &poly,
                            -41.0,
                            gap,
                            cross,
                            el.roughness,
                            el.seed,
                        );
                        if !hachure.is_empty() {
                            let _ = writeln!(
                                svg,
                                r#"    <path d="{}" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" />"#,
                                path_cmds_to_svg_d(&hachure),
                                bg_esc,
                                (sw * 0.65).max(1.0)
                            );
                        }
                    }
                }
                FillStyle::None => {}
            }
        }

        // 2. Primary outline / stroke
        let b = el.world_bounds();
        match el.kind {
            WhiteboardElementKind::Rectangle
            | WhiteboardElementKind::StickyNote
            | WhiteboardElementKind::Frame => {
                let outline = rough_rectangle(
                    b.x,
                    b.y,
                    b.width,
                    b.height,
                    el.roundness,
                    el.roughness,
                    el.seed,
                );
                let _ = writeln!(
                    svg,
                    r#"    <path d="{}" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"{} />"#,
                    path_cmds_to_svg_d(&outline),
                    stroke_esc,
                    sw,
                    dash
                );
            }
            WhiteboardElementKind::Diamond => {
                let outline = rough_diamond(b.x, b.y, b.width, b.height, el.roughness, el.seed);
                let _ = writeln!(
                    svg,
                    r#"    <path d="{}" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"{} />"#,
                    path_cmds_to_svg_d(&outline),
                    stroke_esc,
                    sw,
                    dash
                );
            }
            WhiteboardElementKind::Ellipse => {
                let c = b.center();
                let outline =
                    rough_ellipse(c.x, c.y, b.width * 0.5, b.height * 0.5, el.roughness, el.seed);
                let _ = writeln!(
                    svg,
                    r#"    <path d="{}" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"{} />"#,
                    path_cmds_to_svg_d(&outline),
                    stroke_esc,
                    sw,
                    dash
                );
            }
            WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
                let pts = el.world_points();
                if pts.len() >= 2 {
                    let body = rough_polyline(&pts, el.roughness, el.seed);
                    let _ = writeln!(
                        svg,
                        r#"    <path d="{}" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"{} />"#,
                        path_cmds_to_svg_d(&body),
                        stroke_esc,
                        sw,
                        dash
                    );
                    let head_size = (sw * 5.5).max(11.0);
                    let (start_head, start_filled) =
                        arrowhead_paths(pts[0], pts[1], el.start_arrowhead, head_size);
                    if !start_head.is_empty() {
                        let fill_val = if start_filled {
                            stroke_esc.as_str()
                        } else {
                            "none"
                        };
                        let _ = writeln!(
                            svg,
                            r#"    <path d="{}" fill="{}" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round" />"#,
                            path_cmds_to_svg_d(&start_head),
                            fill_val,
                            stroke_esc,
                            sw
                        );
                    }
                    let last = pts.len() - 1;
                    let (end_head, end_filled) =
                        arrowhead_paths(pts[last], pts[last - 1], el.end_arrowhead, head_size);
                    if !end_head.is_empty() {
                        let fill_val = if end_filled {
                            stroke_esc.as_str()
                        } else {
                            "none"
                        };
                        let _ = writeln!(
                            svg,
                            r#"    <path d="{}" fill="{}" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round" />"#,
                            path_cmds_to_svg_d(&end_head),
                            fill_val,
                            stroke_esc,
                            sw
                        );
                    }
                }
            }
            WhiteboardElementKind::Freedraw => {
                let pts = el.world_points();
                if pts.len() >= 2 {
                    let body = rough_polyline(&pts, 0, el.seed);
                    let _ = writeln!(
                        svg,
                        r#"    <path d="{}" fill="none" stroke="{}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round" />"#,
                        path_cmds_to_svg_d(&body),
                        stroke_esc,
                        sw
                    );
                }
            }
            WhiteboardElementKind::Text => {}
        }

        // 3. Text labels
        if let Some(raw_text) = el.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            let text_color = if el.kind == WhiteboardElementKind::StickyNote {
                "#1e1e1e".to_string()
            } else {
                stroke.clone()
            };
            let text_color_esc = escape_xml(&text_color);
            let font_size = el.font_size.max(10.0);
            let lines: Vec<&str> = raw_text.lines().collect();
            let line_h = font_size * 1.25;

            match el.kind {
                WhiteboardElementKind::Frame => {
                    let _ = writeln!(
                        svg,
                        r#"    <text x="{:.2}" y="{:.2}" fill="{}" font-family="ui-sans-serif, -apple-system, sans-serif" font-size="{:.1}" font-weight="600">{}</text>"#,
                        b.min_x() + 12.0,
                        b.min_y() + font_size + 6.0,
                        text_color_esc,
                        font_size,
                        escape_xml(raw_text)
                    );
                }
                WhiteboardElementKind::Text => {
                    for (i, line) in lines.iter().enumerate() {
                        let _ = writeln!(
                            svg,
                            r#"    <text x="{:.2}" y="{:.2}" fill="{}" font-family="ui-sans-serif, -apple-system, sans-serif" font-size="{:.1}">{}</text>"#,
                            b.min_x(),
                            b.min_y() + font_size + i as f64 * line_h,
                            text_color_esc,
                            font_size,
                            escape_xml(line)
                        );
                    }
                }
                WhiteboardElementKind::Arrow | WhiteboardElementKind::Line => {
                    let pts = el.world_points();
                    let mid = if pts.len() >= 2 {
                        let mid_seg = pts.len() / 2;
                        pts[mid_seg - 1].lerp(pts[mid_seg], 0.5)
                    } else {
                        b.center()
                    };
                    let _ = writeln!(
                        svg,
                        r#"    <text x="{:.2}" y="{:.2}" fill="{}" text-anchor="middle" font-family="ui-sans-serif, -apple-system, sans-serif" font-size="{:.1}">{}</text>"#,
                        mid.x,
                        mid.y - 6.0,
                        text_color_esc,
                        font_size,
                        escape_xml(raw_text)
                    );
                }
                _ => {
                    let c = b.center();
                    let total_h = lines.len() as f64 * line_h;
                    let start_y = c.y - total_h * 0.5 + font_size * 0.85;
                    for (i, line) in lines.iter().enumerate() {
                        let _ = writeln!(
                            svg,
                            r#"    <text x="{:.2}" y="{:.2}" fill="{}" text-anchor="middle" font-family="ui-sans-serif, -apple-system, sans-serif" font-size="{:.1}">{}</text>"#,
                            c.x,
                            start_y + i as f64 * line_h,
                            text_color_esc,
                            font_size,
                            escape_xml(line)
                        );
                    }
                }
            }
        }

        svg.push_str("  </g>\n");
    }

    svg.push_str("</svg>\n");
    svg
}

// ============================================================================
// Mermaid & Pi Diagram Compiler
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MermaidDirection {
    Td,
    Bt,
    Lr,
    Rl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MermaidShapeStyle {
    Rect,
    RoundedRect,
    Diamond,
    Circle,
    Database,
}

#[derive(Debug, Clone)]
struct ParsedMermaidNode {
    id: String,
    label: String,
    shape: MermaidShapeStyle,
    subgraph: Option<usize>,
}

#[derive(Debug, Clone)]
struct ParsedMermaidEdge {
    from: String,
    to: String,
    label: Option<String>,
    dashed: bool,
    bold: bool,
    has_arrow: bool,
}

#[derive(Debug, Clone)]
struct ParsedSubgraph {
    title: String,
    members: Vec<String>,
}

fn parse_mermaid_direction_header(line: &str) -> Option<MermaidDirection> {
    let mut parts = line.split_whitespace();
    let keyword = parts.next()?.to_ascii_lowercase();
    if keyword != "flowchart" && keyword != "graph" {
        return None;
    }
    let dir = parts.next().unwrap_or("TD").to_ascii_uppercase();
    Some(match dir.as_str() {
        "LR" => MermaidDirection::Lr,
        "RL" => MermaidDirection::Rl,
        "BT" => MermaidDirection::Bt,
        _ => MermaidDirection::Td,
    })
}

fn strip_quotes(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_mermaid_node_token(raw: &str) -> Option<(String, Option<(String, MermaidShapeStyle)>)> {
    let token = raw.trim().trim_end_matches(';').trim();
    if token.is_empty() {
        return None;
    }

    let delim_idx = token.find(['[', '(', '{']);
    let Some(idx) = delim_idx else {
        let id = token.split_whitespace().next()?.trim();
        if id.is_empty() {
            return None;
        }
        return Some((id.to_string(), None));
    };

    let id = token[..idx].trim();
    if id.is_empty() {
        return None;
    }
    let rest = token[idx..].trim();

    let parsed = if let Some(inner) = rest.strip_prefix("[(").and_then(|s| s.strip_suffix(")]")) {
        (strip_quotes(inner), MermaidShapeStyle::Database)
    } else if let Some(inner) = rest.strip_prefix("((").and_then(|s| s.strip_suffix("))")) {
        (strip_quotes(inner), MermaidShapeStyle::Circle)
    } else if let Some(inner) = rest.strip_prefix("([").and_then(|s| s.strip_suffix("])")) {
        (strip_quotes(inner), MermaidShapeStyle::RoundedRect)
    } else if let Some(inner) = rest.strip_prefix("{{").and_then(|s| s.strip_suffix("}}")) {
        (strip_quotes(inner), MermaidShapeStyle::Diamond)
    } else if let Some(inner) = rest.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        (strip_quotes(inner), MermaidShapeStyle::Diamond)
    } else if let Some(inner) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        (strip_quotes(inner), MermaidShapeStyle::Rect)
    } else if let Some(inner) = rest.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        (strip_quotes(inner), MermaidShapeStyle::RoundedRect)
    } else {
        return Some((id.to_string(), None));
    };

    Some((id.to_string(), Some(parsed)))
}

struct EdgeSplit<'a> {
    left: &'a str,
    right: &'a str,
    label: Option<String>,
    dashed: bool,
    bold: bool,
    has_arrow: bool,
}

fn find_next_edge<'a>(line: &'a str) -> Option<EdgeSplit<'a>> {
    // Scan outside brackets/parens/braces/quotes for edge operators:
    // `-.->`, `==>`, `-->`, `---`, plus inline `-- label -->` / `-. label .->` / `== label ==>`
    let bytes = line.as_bytes();
    let mut depth_sq = 0i32;
    let mut depth_paren = 0i32;
    let mut depth_brace = 0i32;
    let mut in_quote: Option<u8> = None;

    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                in_quote = Some(b);
                i += 1;
                continue;
            }
            b'[' => depth_sq += 1,
            b']' => depth_sq = (depth_sq - 1).max(0),
            b'(' => depth_paren += 1,
            b')' => depth_paren = (depth_paren - 1).max(0),
            b'{' => depth_brace += 1,
            b'}' => depth_brace = (depth_brace - 1).max(0),
            _ => {}
        }
        if depth_sq > 0 || depth_paren > 0 || depth_brace > 0 {
            i += 1;
            continue;
        }
        if !line.is_char_boundary(i) {
            i += 1;
            continue;
        }

        let rest = &line[i..];
        // Direct operators
        let direct_match: Option<(usize, bool, bool, bool)> = if rest.starts_with("-.->") {
            Some((4, true, false, true))
        } else if rest.starts_with("==>") {
            Some((3, false, true, true))
        } else if rest.starts_with("-->") {
            Some((3, false, false, true))
        } else if rest.starts_with("---") {
            Some((3, false, false, false))
        } else if rest.starts_with("->") {
            Some((2, false, false, true))
        } else {
            None
        };

        if let Some((op_len, dashed, bold, has_arrow)) = direct_match {
            let left = line[..i].trim();
            let after_op = line[i + op_len..].trim_start();
            let (label, right) = if let Some(after_pipe) = after_op.strip_prefix('|') {
                if let Some(end_pipe) = after_pipe.find('|') {
                    let lbl = after_pipe[..end_pipe].trim();
                    let r = after_pipe[end_pipe + 1..].trim();
                    (
                        if lbl.is_empty() {
                            None
                        } else {
                            Some(lbl.to_string())
                        },
                        r,
                    )
                } else {
                    (None, after_op)
                }
            } else {
                (None, after_op)
            };
            if !left.is_empty() && !right.is_empty() {
                return Some(EdgeSplit {
                    left,
                    right,
                    label,
                    dashed,
                    bold,
                    has_arrow,
                });
            }
        }

        // Inline labeled operators: `-- label -->`, `-. label .->`, `== label ==>`
        if rest.starts_with("-. ")
            && let Some(end_idx) = rest[3..].find(".->")
        {
            let lbl = rest[3..3 + end_idx].trim();
            let right = rest[3 + end_idx + 3..].trim();
            let left = line[..i].trim();
            if !left.is_empty() && !right.is_empty() {
                return Some(EdgeSplit {
                    left,
                    right,
                    label: (!lbl.is_empty()).then(|| lbl.to_string()),
                    dashed: true,
                    bold: false,
                    has_arrow: true,
                });
            }
        } else if rest.starts_with("== ")
            && let Some(end_idx) = rest[3..].find("==>")
        {
            let lbl = rest[3..3 + end_idx].trim();
            let right = rest[3 + end_idx + 3..].trim();
            let left = line[..i].trim();
            if !left.is_empty() && !right.is_empty() {
                return Some(EdgeSplit {
                    left,
                    right,
                    label: (!lbl.is_empty()).then(|| lbl.to_string()),
                    dashed: false,
                    bold: true,
                    has_arrow: true,
                });
            }
        } else if rest.starts_with("-- ")
            && let Some(end_idx) = rest[3..].find("-->")
        {
            let lbl = rest[3..3 + end_idx].trim();
            let right = rest[3 + end_idx + 3..].trim();
            let left = line[..i].trim();
            if !left.is_empty() && !right.is_empty() {
                return Some(EdgeSplit {
                    left,
                    right,
                    label: (!lbl.is_empty()).then(|| lbl.to_string()),
                    dashed: false,
                    bold: false,
                    has_arrow: true,
                });
            }
        }

        i += 1;
    }

    None
}

fn upsert_mermaid_node(
    nodes: &mut Vec<ParsedMermaidNode>,
    index: &mut HashMap<String, usize>,
    subgraphs: &mut [ParsedSubgraph],
    active_subgraph: Option<usize>,
    token: &str,
) -> Option<String> {
    let (id, meta) = parse_mermaid_node_token(token)?;
    if let Some(&pos) = index.get(&id) {
        if let Some((label, shape)) = meta {
            if !label.is_empty() {
                nodes[pos].label = label;
            }
            nodes[pos].shape = shape;
        }
        if nodes[pos].subgraph.is_none()
            && let Some(sg_idx) = active_subgraph
        {
            nodes[pos].subgraph = Some(sg_idx);
            if let Some(sg) = subgraphs.get_mut(sg_idx)
                && !sg.members.contains(&id)
            {
                sg.members.push(id.clone());
            }
        }
        return Some(id);
    }

    let (label, shape) = match meta {
        Some((lbl, shp)) if !lbl.is_empty() => (lbl, shp),
        Some((_, shp)) => (id.clone(), shp),
        None => (id.clone(), MermaidShapeStyle::Rect),
    };
    let pos = nodes.len();
    nodes.push(ParsedMermaidNode {
        id: id.clone(),
        label,
        shape,
        subgraph: active_subgraph,
    });
    index.insert(id.clone(), pos);
    if let Some(sg_idx) = active_subgraph
        && let Some(sg) = subgraphs.get_mut(sg_idx)
        && !sg.members.contains(&id)
    {
        sg.members.push(id.clone());
    }
    Some(id)
}

fn parse_subgraph_title(line: &str) -> String {
    let rest = line
        .strip_prefix("subgraph")
        .or_else(|| line.strip_prefix("SUBGRAPH"))
        .unwrap_or("")
        .trim();
    if rest.is_empty() {
        return "Group".to_string();
    }
    if let Some(start) = rest.find('[')
        && let Some(end) = rest.rfind(']')
        && end > start
    {
        return strip_quotes(&rest[start + 1..end]);
    }
    strip_quotes(rest)
}

/// Compiles a Mermaid `flowchart` / `graph` diagram (including `subgraph ... end`,
/// node shapes `[]`, `()`, `{}`, `(())`, `[()]`, and edge styles `-->`, `-.->`, `==>`, `---`)
/// into cleanly laid-out, color-coded whiteboard elements with bound arrows.
pub fn compile_mermaid_to_whiteboard(mermaid: &str, origin: Vec2) -> Vec<WhiteboardElement> {
    let mut direction = MermaidDirection::Td;
    let mut nodes: Vec<ParsedMermaidNode> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<ParsedMermaidEdge> = Vec::new();
    let mut subgraphs: Vec<ParsedSubgraph> = Vec::new();
    let mut subgraph_stack: Vec<usize> = Vec::new();

    for raw_line in mermaid.lines() {
        let line = raw_line.trim().trim_end_matches(';').trim();
        if line.is_empty() || line.starts_with("%%") || line.starts_with("```") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("classdef ")
            || lower.starts_with("class ")
            || lower.starts_with("style ")
            || lower.starts_with("linkstyle ")
            || lower.starts_with("click ")
        {
            continue;
        }

        if let Some(dir) = parse_mermaid_direction_header(line) {
            direction = dir;
            continue;
        }
        if lower.starts_with("direction ") {
            let dir_tok = line[10..].trim().to_ascii_uppercase();
            direction = match dir_tok.as_str() {
                "LR" => MermaidDirection::Lr,
                "RL" => MermaidDirection::Rl,
                "BT" => MermaidDirection::Bt,
                _ => MermaidDirection::Td,
            };
            continue;
        }
        if lower == "subgraph" || lower.starts_with("subgraph ") {
            let title = parse_subgraph_title(line);
            let idx = subgraphs.len();
            subgraphs.push(ParsedSubgraph {
                title,
                members: Vec::new(),
            });
            subgraph_stack.push(idx);
            continue;
        }
        if lower == "end" {
            let _ = subgraph_stack.pop();
            continue;
        }

        let active_sg = subgraph_stack.last().copied();
        if find_next_edge(line).is_some() {
            let mut remaining = line;
            while let Some(split) = find_next_edge(remaining) {
                let from_id = upsert_mermaid_node(
                    &mut nodes,
                    &mut node_index,
                    &mut subgraphs,
                    active_sg,
                    split.left,
                );
                // If `split.right` itself contains another chained edge, grab its left side
                let (next_target_tok, next_remaining) = match find_next_edge(split.right) {
                    Some(chained) => (chained.left, Some(split.right)),
                    None => (split.right, None),
                };
                let to_id = upsert_mermaid_node(
                    &mut nodes,
                    &mut node_index,
                    &mut subgraphs,
                    active_sg,
                    next_target_tok,
                );
                if let (Some(from), Some(to)) = (from_id, to_id) {
                    edges.push(ParsedMermaidEdge {
                        from,
                        to,
                        label: split.label,
                        dashed: split.dashed,
                        bold: split.bold,
                        has_arrow: split.has_arrow,
                    });
                }
                match next_remaining {
                    Some(rem) => remaining = rem,
                    None => break,
                }
            }
        } else {
            let _ = upsert_mermaid_node(
                &mut nodes,
                &mut node_index,
                &mut subgraphs,
                active_sg,
                line,
            );
        }
    }

    if nodes.is_empty() {
        return Vec::new();
    }

    // Topological BFS layer assignment with cycle guard
    let n = nodes.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut in_degree: Vec<usize> = vec![0; n];
    for edge in &edges {
        if let (Some(&u), Some(&v)) = (node_index.get(&edge.from), node_index.get(&edge.to))
            && u != v
        {
            adj[u].push(v);
            in_degree[v] += 1;
        }
    }

    let mut layer: Vec<usize> = vec![0; n];
    let mut visited: Vec<bool> = vec![false; n];
    let mut queue: VecDeque<usize> = VecDeque::new();

    for (i, &deg) in in_degree.iter().enumerate() {
        if deg == 0 {
            queue.push_back(i);
            visited[i] = true;
        }
    }
    if queue.is_empty() {
        queue.push_back(0);
        visited[0] = true;
    }

    let max_relaxations = n.saturating_mul(n).max(16);
    let mut steps = 0usize;
    while let Some(u) = queue.pop_front() {
        if steps >= max_relaxations {
            break;
        }
        steps += 1;
        for &v in &adj[u] {
            let candidate = layer[u] + 1;
            if candidate > layer[v] && candidate < n {
                layer[v] = candidate;
                queue.push_back(v);
                visited[v] = true;
            } else if !visited[v] {
                visited[v] = true;
                queue.push_back(v);
            }
        }
        // Pick up disconnected components
        if queue.is_empty()
            && let Some(next_unvisited) = visited.iter().position(|&vis| !vis)
        {
            visited[next_unvisited] = true;
            queue.push_back(next_unvisited);
        }
    }

    let max_layer = layer.iter().copied().max().unwrap_or(0);
    let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); max_layer + 1];
    for (idx, &l) in layer.iter().enumerate() {
        if let Some(bucket) = buckets.get_mut(l) {
            bucket.push(idx);
        }
    }
    // Group siblings by subgraph within each layer for cleaner frames
    for bucket in &mut buckets {
        bucket.sort_by_key(|&idx| (nodes[idx].subgraph.unwrap_or(usize::MAX), idx));
    }

    let is_horizontal = matches!(direction, MermaidDirection::Lr | MermaidDirection::Rl);
    let is_reversed = matches!(direction, MermaidDirection::Bt | MermaidDirection::Rl);
    let primary_gap = if is_horizontal { 260.0 } else { 170.0 };
    let secondary_gap = if is_horizontal { 140.0 } else { 230.0 };

    let mut node_elements: Vec<WhiteboardElement> = Vec::with_capacity(n);
    let mut node_element_map: HashMap<String, usize> = HashMap::with_capacity(n);

    for (layer_idx, bucket) in buckets.iter().enumerate() {
        let effective_layer = if is_reversed {
            max_layer - layer_idx
        } else {
            layer_idx
        };
        let count = bucket.len();
        let center_offset = (count.saturating_sub(1) as f64) * 0.5;

        for (slot, &node_idx) in bucket.iter().enumerate() {
            let node = &nodes[node_idx];
            let (kind, w, h, stroke, fill, rounded) = match node.shape {
                MermaidShapeStyle::Diamond => (
                    WhiteboardElementKind::Diamond,
                    164.0,
                    108.0,
                    "#e67700",
                    "#fff3bf",
                    false,
                ),
                MermaidShapeStyle::Circle => (
                    WhiteboardElementKind::Ellipse,
                    156.0,
                    78.0,
                    "#6741d9",
                    "#e5dbff",
                    false,
                ),
                MermaidShapeStyle::Database => (
                    WhiteboardElementKind::Rectangle,
                    172.0,
                    74.0,
                    "#0b7285",
                    "#c5f6fa",
                    true,
                ),
                MermaidShapeStyle::RoundedRect => (
                    WhiteboardElementKind::Rectangle,
                    172.0,
                    68.0,
                    "#2f9e44",
                    "#d3f9d8",
                    true,
                ),
                MermaidShapeStyle::Rect => (
                    WhiteboardElementKind::Rectangle,
                    172.0,
                    68.0,
                    "#1971c2",
                    "#d0ebff",
                    true,
                ),
            };

            // Grow width gently for longer labels
            let label_w = (node.label.chars().count() as f64 * 9.5 + 36.0).clamp(w, 280.0);
            let p_coord = effective_layer as f64 * primary_gap;
            let s_coord = (slot as f64 - center_offset) * secondary_gap;

            let (cx, cy) = if is_horizontal {
                (origin.x + p_coord + label_w * 0.5, origin.y + s_coord)
            } else {
                (origin.x + s_coord, origin.y + p_coord + h * 0.5)
            };

            let mut el =
                WhiteboardElement::new_shape(kind, cx - label_w * 0.5, cy - h * 0.5, label_w, h);
            el.stroke_color = stroke.to_string();
            el.background_color = fill.to_string();
            el.fill_style = FillStyle::Hachure;
            el.roundness = rounded;
            el.text = Some(node.label.clone());
            el.font_size = 15.0;

            node_element_map.insert(node.id.clone(), node_elements.len());
            node_elements.push(el);
        }
    }

    // Build Frame elements for non-empty subgraphs first so they sit behind child nodes
    let mut result: Vec<WhiteboardElement> = Vec::with_capacity(
        subgraphs.len() + node_elements.len() + edges.len(),
    );
    for sg in &subgraphs {
        let mut bounds: Option<WorldRect> = None;
        for member_id in &sg.members {
            if let Some(&el_idx) = node_element_map.get(member_id) {
                let b = node_elements[el_idx].world_bounds();
                bounds = Some(match bounds {
                    Some(prev) => prev.union(b),
                    None => b,
                });
            }
        }
        if let Some(b) = bounds {
            let pad_x = 28.0;
            let pad_top = 42.0;
            let pad_bottom = 26.0;
            let frame = WhiteboardElement::new_frame(
                b.min_x() - pad_x,
                b.min_y() - pad_top,
                b.width + pad_x * 2.0,
                b.height + pad_top + pad_bottom,
                sg.title.clone(),
            );
            let frame_id = frame.id.clone();
            for member_id in &sg.members {
                if let Some(&el_idx) = node_element_map.get(member_id) {
                    node_elements[el_idx].frame_id = Some(frame_id.clone());
                }
            }
            result.push(frame);
        }
    }

    // Build edge elements referencing node element IDs
    let mut edge_elements: Vec<WhiteboardElement> = Vec::with_capacity(edges.len());
    for edge in &edges {
        let (Some(&from_idx), Some(&to_idx)) = (
            node_element_map.get(&edge.from),
            node_element_map.get(&edge.to),
        ) else {
            continue;
        };
        let from_el = &node_elements[from_idx];
        let to_el = &node_elements[to_idx];
        let kind = if edge.has_arrow {
            WhiteboardElementKind::Arrow
        } else {
            WhiteboardElementKind::Line
        };
        let mut conn = WhiteboardElement::new_connector(
            kind,
            from_el.world_bounds().center(),
            to_el.world_bounds().center(),
        );
        conn.start_binding = Some(ArrowBinding::new(from_el.id.clone(), 0.0, 6.0));
        conn.end_binding = Some(ArrowBinding::new(to_el.id.clone(), 0.0, 6.0));
        conn.stroke_style = if edge.dashed {
            StrokeStyle::Dashed
        } else {
            StrokeStyle::Solid
        };
        conn.stroke_width = if edge.bold { 3.5 } else { 2.0 };
        conn.text = edge.label.clone();
        conn.font_size = 13.0;
        edge_elements.push(conn);
    }

    result.extend(node_elements);
    result.extend(edge_elements);
    recompute_bound_arrows(&mut result);
    result
}

/// Extracts a fenced ```` ```mermaid ```` block from agent output, or falls back to raw
/// `flowchart`/`graph` lines if no fence is present.
pub fn extract_mermaid_block(text: &str) -> Option<String> {
    let mut in_mermaid = false;
    let mut captured: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_mermaid {
            if let Some(rest) = trimmed.strip_prefix("```") {
                let tag = rest.trim().to_ascii_lowercase();
                if tag == "mermaid" {
                    in_mermaid = true;
                    captured.clear();
                }
            }
        } else if trimmed.starts_with("```") {
            let block = captured.join("\n").trim().to_string();
            if !block.is_empty() {
                return Some(block);
            }
            in_mermaid = false;
        } else {
            captured.push(line);
        }
    }
    if in_mermaid {
        let block = captured.join("\n").trim().to_string();
        if !block.is_empty() {
            return Some(block);
        }
    }

    // Fallback: look for raw `flowchart` or `graph` lines
    let mut started = false;
    let mut raw_lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if !started {
            if parse_mermaid_direction_header(trimmed).is_some() {
                started = true;
                raw_lines.push(line);
            }
        } else if trimmed.is_empty() {
            break;
        } else {
            raw_lines.push(line);
        }
    }
    if raw_lines.is_empty() {
        None
    } else {
        Some(raw_lines.join("\n").trim().to_string())
    }
}

/// Builds a structured prompt instructing `pi.dev` to inspect the workspace and return
/// a clean ```mermaid flowchart block suitable for compilation onto the whiteboard.
pub fn build_pi_diagram_prompt(user_prompt: &str, workspace_name: &str) -> String {
    let ws = if workspace_name.trim().is_empty() {
        "the current workspace"
    } else {
        workspace_name.trim()
    };
    format!(
        "Inspect the `{ws}` project as needed and generate a clear, well-structured Mermaid flowchart diagram for the following request:\n\
         \n\
         Request: {req}\n\
         \n\
         Output requirements:\n\
         - Return a single fenced ```mermaid code block starting with `flowchart TD` or `flowchart LR`.\n\
         - Group related components using `subgraph Title ... end` blocks.\n\
         - Use clear node shapes: `id[Service]`, `id{{Decision}}`, `id((Actor/Endpoint))`, `id[(Database)]`.\n\
         - Label edges concisely with `A -->|label| B`, use `-.->` for async/optional flows, and `==>` for primary critical paths.\n\
         - Keep labels short (2-5 words) so the compiled Excalidraw whiteboard is crisp and readable.",
        req = user_prompt.trim()
    )
}

// ============================================================================
// 6. Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn excalidraw_v2_json_roundtrip_and_official_schema_keys() {
        let mut doc = WhiteboardDocument::new();
        let mut rect =
            WhiteboardElement::new_shape(WhiteboardElementKind::Rectangle, 10.0, 20.0, 160.0, 80.0);
        rect.stroke_color = "#1971c2".to_string();
        rect.background_color = "#d0ebff".to_string();
        rect.fill_style = FillStyle::CrossHatch;
        rect.text = Some("API Gateway".to_string());

        let mut arrow = WhiteboardElement::new_connector(
            WhiteboardElementKind::Arrow,
            Vec2::new(170.0, 60.0),
            Vec2::new(300.0, 60.0),
        );
        arrow.start_binding = Some(ArrowBinding::new(rect.id.clone(), 0.0, 4.0));
        arrow.end_arrowhead = Arrowhead::Triangle;

        doc.elements.push(rect);
        doc.elements.push(arrow);

        let json = serde_json::to_string_pretty(&doc).expect("serialize doc");
        assert!(json.contains(r#""type": "excalidraw""#));
        assert!(json.contains(r#""version": 2"#));
        assert!(json.contains(r#""appState""#));
        assert!(json.contains(r##""strokeColor": "#1971c2""##));
        assert!(json.contains(r#""fillStyle": "cross-hatch""#));
        assert!(json.contains(r#""startBinding""#));
        assert!(json.contains(r#""elementId""#));
        assert!(json.contains(r#""endArrowhead": "triangle""#));

        let parsed: WhiteboardDocument = serde_json::from_str(&json).expect("deserialize doc");
        assert_eq!(parsed, doc);

        // Compatibility with official excalidraw.com export (null arrowheads, object roundness, image type)
        let official_json = r##"{
            "type": "excalidraw",
            "version": 2,
            "source": "https://excalidraw.com",
            "elements": [
                {
                    "id": "ext-1",
                    "type": "rectangle",
                    "x": 50,
                    "y": 60,
                    "width": 120,
                    "height": 70,
                    "strokeColor": "#1e1e1e",
                    "backgroundColor": "#a5d8ff",
                    "fillStyle": "hachure",
                    "strokeWidth": 2,
                    "strokeStyle": "solid",
                    "roughness": 1,
                    "opacity": 100,
                    "roundness": { "type": 3 },
                    "seed": 424242,
                    "startArrowhead": null,
                    "endArrowhead": null,
                    "isDeleted": false
                },
                {
                    "id": "ext-img",
                    "type": "image",
                    "x": 200,
                    "y": 60,
                    "width": 100,
                    "height": 100,
                    "roundness": null
                }
            ],
            "appState": {
                "viewBackgroundColor": "#ffffff",
                "gridSize": 20
            },
            "files": { "img1": { "mimeType": "image/png" } }
        }"##;

        let imported: WhiteboardDocument =
            serde_json::from_str(official_json).expect("import excalidraw.com JSON");
        assert_eq!(imported.elements.len(), 2);
        assert!(imported.elements[0].roundness);
        assert_eq!(imported.elements[0].start_arrowhead, Arrowhead::None);
        assert_eq!(imported.elements[1].kind, WhiteboardElementKind::Rectangle);
        assert!(!imported.elements[1].roundness);
        assert!(imported.files.get("img1").is_some());
    }

    #[test]
    fn rough_geometry_is_bit_deterministic_and_hachure_clips_polygons() {
        let a = Vec2::new(0.0, 0.0);
        let b = Vec2::new(200.0, 40.0);

        // Crisp roughness == 0 produces exact single straight line
        let crisp = rough_line(a, b, 0, 99);
        assert_eq!(crisp, vec![PathCmd::MoveTo(a), PathCmd::LineTo(b)]);

        // Roughness >= 1 is 2-pass and bit-identical across calls with same seed
        let run1 = rough_line(a, b, 1, 12345);
        let run2 = rough_line(a, b, 1, 12345);
        let run_other = rough_line(a, b, 1, 54321);
        assert_eq!(run1, run2);
        assert_ne!(run1, run_other);
        assert_eq!(run1.len(), 4); // 2 passes * (MoveTo + CubicTo)

        let rect1 = rough_rectangle(10.0, 20.0, 140.0, 90.0, true, 1, 777);
        let rect2 = rough_rectangle(10.0, 20.0, 140.0, 90.0, true, 1, 777);
        assert_eq!(rect1, rect2);
        assert!(!rect1.is_empty());

        let diamond1 = rough_diamond(0.0, 0.0, 100.0, 100.0, 2, 888);
        let diamond2 = rough_diamond(0.0, 0.0, 100.0, 100.0, 2, 888);
        assert_eq!(diamond1, diamond2);

        let ellipse1 = rough_ellipse(100.0, 100.0, 60.0, 40.0, 1, 999);
        let ellipse2 = rough_ellipse(100.0, 100.0, 60.0, 40.0, 1, 999);
        assert_eq!(ellipse1, ellipse2);

        // Hachure scanline clipping stays inside bounding box & cross-hatch doubles passes
        let poly = ellipse_polygon(100.0, 100.0, 50.0, 30.0, 24);
        let single = hachure_fill_polygon(&poly, -41.0, 10.0, false, 0, 42);
        let cross = hachure_fill_polygon(&poly, -41.0, 10.0, true, 0, 42);
        assert!(!single.is_empty());
        assert!(cross.len() > single.len());
        let bounds = WorldRect::from_min_max(49.0, 69.0, 151.0, 131.0);
        for cmd in &single {
            if let PathCmd::MoveTo(p) | PathCmd::LineTo(p) = *cmd {
                assert!(
                    bounds.contains_point(p),
                    "hachure point {p:?} outside ellipse bounds"
                );
            }
        }
    }

    #[test]
    fn camera_world_screen_roundtrip_and_zoom_at_invariant() {
        let mut cam = Camera2D::new(-40.0, 25.0, 1.5);
        let world_pt = Vec2::new(123.5, -87.25);
        let screen_pt = cam.world_to_screen(world_pt);
        let back = cam.screen_to_world(screen_pt);
        assert!((back.x - world_pt.x).abs() < 1e-9);
        assert!((back.y - world_pt.y).abs() < 1e-9);

        // Cursor-anchored zoom must preserve world point under screen cursor
        let cursor_screen = Vec2::new(320.0, 240.0);
        let world_before = cam.screen_to_world(cursor_screen);
        cam.zoom_at(cursor_screen, 3.25);
        let world_after = cam.screen_to_world(cursor_screen);
        assert!((world_after.x - world_before.x).abs() < 1e-9);
        assert!((world_after.y - world_before.y).abs() < 1e-9);

        // Zoom clamping
        cam.zoom_at(cursor_screen, 50.0);
        assert!((cam.zoom - MAX_CAMERA_ZOOM).abs() < 1e-9);
        cam.zoom_at(cursor_screen, 0.001);
        assert!((cam.zoom - MIN_CAMERA_ZOOM).abs() < 1e-9);
    }

    #[test]
    fn hit_testing_marquee_resize_handles_and_arrow_binding_recompute() {
        let mut rect_a =
            WhiteboardElement::new_shape(WhiteboardElementKind::Rectangle, 0.0, 0.0, 100.0, 60.0);
        rect_a.id = "a".to_string();
        let mut rect_b =
            WhiteboardElement::new_shape(WhiteboardElementKind::Ellipse, 250.0, 0.0, 100.0, 60.0);
        rect_b.id = "b".to_string();
        let mut arrow = WhiteboardElement::new_connector(
            WhiteboardElementKind::Arrow,
            Vec2::new(50.0, 30.0),
            Vec2::new(300.0, 30.0),
        );
        arrow.id = "arr".to_string();
        arrow.start_binding = Some(ArrowBinding::new("a", 0.0, 4.0));
        arrow.end_binding = Some(ArrowBinding::new("b", 0.0, 4.0));

        let mut elements = vec![rect_a, rect_b, arrow];
        recompute_bound_arrows(&mut elements);

        // Arrow should now start at right perimeter of `a` (x = 104) and end at left perimeter of `b` (x = 246)
        let pts = elements[2].world_points();
        assert!((pts[0].x - 104.0).abs() < 1e-6);
        assert!((pts[0].y - 30.0).abs() < 1e-6);
        assert!((pts[1].x - 246.0).abs() < 1e-6);
        assert!((pts[1].y - 30.0).abs() < 1e-6);

        // Move `b` downwards and verify bound arrow follows automatically
        elements[1].y = 120.0;
        recompute_bound_arrows(&mut elements);
        let moved_pts = elements[2].world_points();
        assert!(moved_pts[1].y > 100.0);

        // Hit testing & marquee & resize handles
        assert_eq!(
            hit_test_element(&elements, Vec2::new(50.0, 30.0), 4.0).as_deref(),
            Some("a")
        );
        assert_eq!(
            hit_test_element(&elements, Vec2::new(300.0, 150.0), 4.0).as_deref(),
            Some("b")
        );
        let marquee = WorldRect::from_min_max(-10.0, -10.0, 120.0, 80.0);
        let selected = elements_in_marquee(&elements, marquee);
        assert!(selected.contains(&"a".to_string()));
        assert!(!selected.contains(&"b".to_string()));

        let sel_bounds = selection_bounds(&elements, &["a".to_string()]).expect("bounds");
        assert_eq!(
            hit_test_resize_handle(sel_bounds, Vec2::new(100.0, 60.0), 6.0),
            Some(ResizeHandle::Se)
        );
        assert_eq!(
            hit_test_resize_handle(sel_bounds, Vec2::new(0.0, 0.0), 6.0),
            Some(ResizeHandle::Nw)
        );
    }

    #[test]
    fn undo_redo_history_tracks_bounded_snapshots() {
        let mut history = WhiteboardHistory::new(3);
        let mut current = vec![WhiteboardElement::new_shape(
            WhiteboardElementKind::Rectangle,
            0.0,
            0.0,
            50.0,
            50.0,
        )];
        assert!(!history.can_undo());
        assert!(!history.can_redo());

        history.push(current.clone());
        current[0].x = 20.0;
        history.push(current.clone());
        current[0].x = 40.0;
        history.push(current.clone());
        current[0].x = 60.0;
        history.push(current.clone());
        current[0].x = 80.0;

        // Bounded to 3 undo entries: [20, 40, 60]
        assert!(history.undo(&mut current));
        assert!((current[0].x - 60.0).abs() < 1e-9);
        assert!(history.undo(&mut current));
        assert!((current[0].x - 40.0).abs() < 1e-9);
        assert!(history.undo(&mut current));
        assert!((current[0].x - 20.0).abs() < 1e-9);
        assert!(!history.undo(&mut current));

        // Redo restores step by step
        assert!(history.redo(&mut current));
        assert!((current[0].x - 40.0).abs() < 1e-9);

        // New edit clears redo stack
        history.push(current.clone());
        current[0].x = 999.0;
        assert!(!history.can_redo());
    }

    #[test]
    fn workspace_board_storage_list_load_save_delete_and_containment() {
        let tmp = TempDir::new().expect("tempdir");
        let ws = tmp.path();

        let (board_path, doc) =
            create_whiteboard_file(ws, "My System Architecture!", WhiteboardTemplate::SystemArchitecture)
                .expect("create board");
        assert!(board_path.exists());
        assert!(doc.active_element_count() >= 10);

        // Creating a second board with the same title avoids collisions
        let (board_path_2, _) =
            create_whiteboard_file(ws, "My System Architecture!", WhiteboardTemplate::Blank)
                .expect("create second board");
        assert_ne!(board_path, board_path_2);

        // Top-level workspace `.excalidraw` is also discovered
        let top_level = ws.join("overview.excalidraw");
        save_whiteboard(&top_level, &WhiteboardTemplate::UserFlow.build_document())
            .expect("save top level");

        let listed = list_whiteboards(ws);
        assert_eq!(listed.len(), 3);

        let reloaded = load_whiteboard(&board_path).expect("reload board");
        assert_eq!(reloaded.elements.len(), doc.elements.len());

        // Containment guard blocks deleting outside workspace
        let outside = TempDir::new().expect("outside dir");
        let outside_file = outside.path().join("secret.excalidraw");
        save_whiteboard(&outside_file, &WhiteboardDocument::new()).expect("save outside");
        assert!(delete_whiteboard_file(ws, &outside_file).is_err());
        assert!(outside_file.exists());

        // Deleting valid workspace boards succeeds
        delete_whiteboard_file(ws, &board_path).expect("delete managed board");
        assert!(!board_path.exists());
        delete_whiteboard_file(ws, &top_level).expect("delete top-level board");
        assert!(!top_level.exists());
    }

    #[test]
    fn export_whiteboard_svg_escapes_xml_and_renders_valid_svg() {
        let mut doc = WhiteboardTemplate::UserFlow.build_document();
        let mut text = WhiteboardElement::new_text(
            20.0,
            20.0,
            "Auth <Token> & \"Session\" 'Check'",
            18.0,
        );
        text.id = "xml-test".to_string();
        doc.elements.push(text);

        let svg = export_whiteboard_svg(&doc, true);
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains("<path d=\""));
        assert!(svg.contains("Auth &lt;Token&gt; &amp; &quot;Session&quot; &apos;Check&apos;"));
        assert!(!svg.contains("<Token>"));
    }

    #[test]
    fn mermaid_compiler_handles_shapes_subgraphs_edge_labels_and_extraction() {
        let agent_output = r#"Here is the architecture diagram:

```mermaid
flowchart LR
    subgraph Edge [Edge Layer]
        U((User)) --> G[API Gateway]
    end
    subgraph Core [Backend]
        G -->|Auth| D{Valid Token?}
        D -->|Yes| S(Core Service)
        D -.->|No| E[401 Error]
        S ==> DB[(Postgres)]
    end
```

Let me know if you want to refine it."#;

        let extracted = extract_mermaid_block(agent_output).expect("extract mermaid block");
        assert!(extracted.starts_with("flowchart LR"));

        let elements = compile_mermaid_to_whiteboard(&extracted, Vec2::new(100.0, 100.0));
        let frames: Vec<_> = elements
            .iter()
            .filter(|e| e.kind == WhiteboardElementKind::Frame)
            .collect();
        assert_eq!(frames.len(), 2);

        let diamonds: Vec<_> = elements
            .iter()
            .filter(|e| e.kind == WhiteboardElementKind::Diamond)
            .collect();
        assert_eq!(diamonds.len(), 1);
        assert_eq!(diamonds[0].text.as_deref(), Some("Valid Token?"));

        let ellipses: Vec<_> = elements
            .iter()
            .filter(|e| e.kind == WhiteboardElementKind::Ellipse)
            .collect();
        assert_eq!(ellipses.len(), 1);
        assert_eq!(ellipses[0].text.as_deref(), Some("User"));

        let arrows: Vec<_> = elements
            .iter()
            .filter(|e| e.kind == WhiteboardElementKind::Arrow)
            .collect();
        assert_eq!(arrows.len(), 5);
        assert!(arrows.iter().all(|a| a.start_binding.is_some() && a.end_binding.is_some()));
        assert!(arrows.iter().any(|a| a.text.as_deref() == Some("Auth")));
        assert!(arrows.iter().any(|a| a.stroke_style == StrokeStyle::Dashed));
        assert!(arrows.iter().any(|a| (a.stroke_width - 3.5).abs() < 1e-6));

        let prompt = build_pi_diagram_prompt("Map the auth pipeline", "term-emu");
        assert!(prompt.contains("term-emu"));
        assert!(prompt.contains("```mermaid"));
    }
}
