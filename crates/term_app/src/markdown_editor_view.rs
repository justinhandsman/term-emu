use crate::components::{TextInput, TextInputEvent};
use bezel::icons::{self, glyph};
use bezel::theme::{Appearance, TextStyle, Theme as BezelTheme, Typeset as _};
use bezel::ui::context_menu::{ContextMenu, Place, SecondaryPress as _};
use bezel::ui::menu::Item as MenuItem;
use bezel::ui::popover::{self, Popup};
use bezel::ui::scroll;
use bezel::ui::tooltip::Tooltip;
use bezel::ui::widgets::{
    Button, ButtonStyle, Buttons as _, Content as _, Controls as _, Layout as _, SplitStyle,
    Status as _, status_dot,
};
use bezel_editor::{
    AppExt as _, Chrome, Editor, EditorEvent, HIGHLIGHT_MARK, Mode, SlashAction, SlashAt,
    SlashItem, SlashRow, slash_defaults,
};
use bezel_markdown::{
    AppExt as _, BlockKind as MdBlockKind, Cursor as MdCursor, HighlightColor, MarkPaint, Marks,
    Part as MdPart, Selection as MdSelection, Text as MdText, default_highlight,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, AppContext, Axis, ClickEvent, ClipboardItem, Context, CursorStyle,
    DragMoveEvent, Empty, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Global, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point,
    Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, canvas, div, linear_color_stop, linear_gradient, point, rgba,
};
use crate::theme::{AppThemeState, px};
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use term_core::markdown_doc::{
    NoteStats, PageMeta, build_note_info_with_meta, compose_note_markdown_with_meta,
    compute_note_stats, create_note_with_meta, current_unix_secs, format_relative_timestamp,
    load_note_with_meta, note_templates, notes_root, rename_note_file, save_note_with_meta,
    set_note_pinned, slugify_note, starter_welcome_body,
};
use term_core::{NoteFileInfo, PaneId, delete_note, list_notes};

const SAVE_DEBOUNCE_MS: u64 = 350;
const DEFAULT_SIDEBAR_WIDTH_PX: f32 = 236.0;
const MIN_SIDEBAR_WIDTH_PX: f32 = 180.0;
const MAX_SIDEBAR_WIDTH_PX: f32 = 420.0;
const DEFAULT_OUTLINE_WIDTH_PX: f32 = 210.0;
const MIN_OUTLINE_WIDTH_PX: f32 = 160.0;
const MAX_OUTLINE_WIDTH_PX: f32 = 360.0;
const TOP_BAR_HEIGHT_PX: f32 = BezelTheme::TITLEBAR_HEIGHT;
const COMPACT_TOP_BAR_BREAKPOINT_PX: f32 = 640.0;
const NARROW_SIDEBAR_BREAKPOINT_PX: f32 = 680.0;
const NARROW_OUTLINE_BREAKPOINT_PX: f32 = 960.0;
const EDITORIAL_MAX_WIDTH_PX: f32 = 760.0;
const COVER_HEIGHT_PX: f32 = 112.0;

const PAGE_ICONS: &[&str] = &[
    "📝", "🚀", "🧠", "🐛", "⚡", "🎯", "📐", "📊", "🔒", "💡", "📚", "✨",
];

const DEFAULT_MERMAID_CODE: &str = "\
flowchart LR
  Idea[Draft Spec] --> Review[Team Review]
  Review --> Ship[Ship Feature]";

const DEFAULT_BAR_CHART_CODE: &str = "\
Parse: 12
Layout: 24
Paint: 9";

const DEFAULT_VEGA_LITE_CODE: &str = "\
{
  \"title\": \"Latency by Stage (ms)\",
  \"data\": {
    \"values\": [
      { \"stage\": \"Parse\", \"ms\": 12 },
      { \"stage\": \"Layout\", \"ms\": 24 },
      { \"stage\": \"Paint\", \"ms\": 9 }
    ]
  },
  \"mark\": \"bar\",
  \"encoding\": {
    \"x\": { \"field\": \"stage\", \"type\": \"nominal\" },
    \"y\": { \"field\": \"ms\", \"type\": \"quantitative\" }
  }
}";

/// Marker global ensuring `bezel-editor` custom slash items and highlight marks
/// are registered once per GPUI `App`.
struct NotesEditorConfigured;

impl Global for NotesEditorConfigured {}

fn build_notion_slash_items() -> Vec<SlashItem> {
    let mut items = vec![SlashItem::Heading("Blocks".into())];
    items.extend(slash_defaults());
    items.push(SlashItem::Heading("Visuals".into()));
    items.push(SlashItem::Row(SlashRow {
        label: "Mermaid diagram".into(),
        icon: Some(glyph::Workflow.into()),
        action: SlashAction::Run(Rc::new(|at: SlashAt, _, cx| {
            at.editor
                .update(cx, |editor, cx| {
                    editor.place_block(
                        at.block,
                        MdBlockKind::Code {
                            language: Some("mermaid".to_string()),
                            code: MdText::plain(DEFAULT_MERMAID_CODE),
                            height: None,
                        },
                        cx,
                    );
                })
                .ok();
        })),
    }));
    items.push(SlashItem::Row(SlashRow {
        label: "Bar chart".into(),
        icon: Some(glyph::ChartColumn.into()),
        action: SlashAction::Run(Rc::new(|at: SlashAt, _, cx| {
            at.editor
                .update(cx, |editor, cx| {
                    editor.place_block(
                        at.block,
                        MdBlockKind::Code {
                            language: Some("chart".to_string()),
                            code: MdText::plain(DEFAULT_BAR_CHART_CODE),
                            height: None,
                        },
                        cx,
                    );
                })
                .ok();
        })),
    }));
    items.push(SlashItem::Row(SlashRow {
        label: "Vega-Lite chart".into(),
        icon: Some(glyph::ChartArea.into()),
        action: SlashAction::Run(Rc::new(|at: SlashAt, _, cx| {
            at.editor
                .update(cx, |editor, cx| {
                    editor.place_block(
                        at.block,
                        MdBlockKind::Code {
                            language: Some("vega-lite".to_string()),
                            code: MdText::plain(DEFAULT_VEGA_LITE_CODE),
                            height: None,
                        },
                        cx,
                    );
                })
                .ok();
        })),
    }));
    items
}

fn ensure_bezel_editor_configured(cx: &mut App) {
    if cx.has_global::<NotesEditorConfigured>() {
        return;
    }
    cx.set_global(NotesEditorConfigured);

    if cx.marks().is_empty() {
        cx.set_marks(Marks::new().with(HIGHLIGHT_MARK, "=="));
        cx.set_mark_paint(|name, theme| {
            if name == HIGHLIGHT_MARK {
                Some(MarkPaint {
                    background: Some(default_highlight(HighlightColor::Yellow, theme)),
                    ..Default::default()
                })
            } else {
                None
            }
        });
    }

    cx.set_slash_items(build_notion_slash_items());
}

#[derive(Debug, Clone)]
pub enum MarkdownViewEvent {
    Focused(PaneId),
    SendToAgent { cwd: PathBuf, prompt: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SaveState {
    Saved,
    Pending,
    Saving,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NoticeState {
    message: String,
}

/// Which anchored floating picker popover is open over the Notion page canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PagePickerPopup {
    IconFromStrip,
    IconFromBadge,
    CoverFromStrip,
    CoverFromBanner,
}

/// Mutually exclusive inline panel state in the sidebar/properties chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlinePanel {
    Templates,
    AddTag,
}

/// Which split handle is currently being dragged in the Notes workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotesSplitEdge {
    Sidebar,
    Outline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NotesSplitDrag {
    pane_seed: u64,
    edge: NotesSplitEdge,
}

/// Responsive visibility state for a collapsible rail (left Pages sidebar or right Outline).
/// Auto-collapses below its narrow breakpoint unless explicitly opened while narrow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RailVisibility {
    open: bool,
    narrow_override: bool,
}

impl RailVisibility {
    const fn new(open: bool) -> Self {
        Self {
            open,
            narrow_override: false,
        }
    }

    fn sync_viewport(&mut self, viewport_width_px: f32, narrow_breakpoint_px: f32) {
        if viewport_width_px >= narrow_breakpoint_px {
            self.narrow_override = false;
        }
    }

    fn is_visible(self, viewport_width_px: f32, narrow_breakpoint_px: f32) -> bool {
        self.open && (self.narrow_override || viewport_width_px >= narrow_breakpoint_px)
    }

    fn resolve(&mut self, viewport_width_px: f32, narrow_breakpoint_px: f32) -> bool {
        self.sync_viewport(viewport_width_px, narrow_breakpoint_px);
        self.is_visible(viewport_width_px, narrow_breakpoint_px)
    }

    fn toggle(&mut self, viewport_width_px: f32, narrow_breakpoint_px: f32) {
        self.sync_viewport(viewport_width_px, narrow_breakpoint_px);
        let is_narrow = viewport_width_px < narrow_breakpoint_px;
        let currently_visible = self.is_visible(viewport_width_px, narrow_breakpoint_px);
        if currently_visible {
            self.open = false;
            self.narrow_override = false;
        } else {
            self.open = true;
            self.narrow_override = is_narrow;
        }
    }

    fn close(&mut self) {
        self.open = false;
        self.narrow_override = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoteRowMenuAction {
    TogglePin,
    Duplicate,
    CopyPath,
    SendToAgent,
    Delete,
}

fn clamp_sidebar_width(width_px: f32) -> f32 {
    if !width_px.is_finite() {
        return DEFAULT_SIDEBAR_WIDTH_PX;
    }
    width_px.clamp(MIN_SIDEBAR_WIDTH_PX, MAX_SIDEBAR_WIDTH_PX)
}

fn clamp_outline_width(width_px: f32) -> f32 {
    if !width_px.is_finite() {
        return DEFAULT_OUTLINE_WIDTH_PX;
    }
    width_px.clamp(MIN_OUTLINE_WIDTH_PX, MAX_OUTLINE_WIDTH_PX)
}

/// Generates a clean duplicate page title and non-colliding `.md` filename
/// (e.g. `"Spec"` -> `("Spec (Copy)", "spec-copy.md")`, then `"Spec (Copy 2)"` -> `"spec-copy-2.md"`).
fn duplicate_page_title_and_filename(
    source_title: &str,
    existing_filenames: &[String],
) -> (String, String) {
    let base = source_title.trim();
    let base = if base.is_empty() {
        "Untitled Page"
    } else {
        base
    };
    let candidate_exists = |filename: &str| {
        existing_filenames
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(filename))
    };

    let first_title = format!("{base} (Copy)");
    let first_filename = format!("{}.md", slugify_note(&first_title));
    if !candidate_exists(&first_filename) {
        return (first_title, first_filename);
    }

    for n in 2..=9999u32 {
        let title = format!("{base} (Copy {n})");
        let filename = format!("{}.md", slugify_note(&title));
        if !candidate_exists(&filename) {
            return (title, filename);
        }
    }

    let fallback_title = format!("{base} (Copy)");
    let fallback_filename = format!(
        "{}-{}.md",
        slugify_note(&fallback_title),
        current_unix_secs()
    );
    (fallback_title, fallback_filename)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoverPreset {
    Aurora,
    Ocean,
    Ember,
    Forest,
    Violet,
    Slate,
}

impl CoverPreset {
    const ALL: [Self; 6] = [
        Self::Aurora,
        Self::Ocean,
        Self::Ember,
        Self::Forest,
        Self::Violet,
        Self::Slate,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Aurora => "aurora",
            Self::Ocean => "ocean",
            Self::Ember => "ember",
            Self::Forest => "forest",
            Self::Violet => "violet",
            Self::Slate => "slate",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Aurora => "Aurora",
            Self::Ocean => "Ocean",
            Self::Ember => "Ember",
            Self::Forest => "Forest",
            Self::Violet => "Violet",
            Self::Slate => "Slate",
        }
    }

    fn from_key(key: &str) -> Self {
        match key.trim().to_ascii_lowercase().as_str() {
            "ocean" => Self::Ocean,
            "ember" => Self::Ember,
            "forest" => Self::Forest,
            "violet" => Self::Violet,
            "slate" => Self::Slate,
            _ => Self::Aurora,
        }
    }

    fn gradient_colors(self, appearance: Appearance) -> (Hsla, Hsla) {
        if appearance.is_dark() {
            match self {
                Self::Aurora => (rgba(0x4c1d95cc).into(), rgba(0x0f766ecc).into()),
                Self::Ocean => (rgba(0x1e3a8acc).into(), rgba(0x0e7490cc).into()),
                Self::Ember => (rgba(0x9a3412cc).into(), rgba(0x9f1239cc).into()),
                Self::Forest => (rgba(0x14532dcc).into(), rgba(0x115e59cc).into()),
                Self::Violet => (rgba(0x5b21b6cc).into(), rgba(0x86198fcc).into()),
                Self::Slate => (rgba(0x1e293bcc).into(), rgba(0x334155cc).into()),
            }
        } else {
            match self {
                Self::Aurora => (rgba(0xc4b5fdff).into(), rgba(0x99f6e4ff).into()),
                Self::Ocean => (rgba(0xbfdbfeff).into(), rgba(0xa5f3fcff).into()),
                Self::Ember => (rgba(0xfed7aaff).into(), rgba(0xfecdd3ff).into()),
                Self::Forest => (rgba(0xbbf7d0ff).into(), rgba(0x99f6e4ff).into()),
                Self::Violet => (rgba(0xddd6feff).into(), rgba(0xf5d0feff).into()),
                Self::Slate => (rgba(0xcbd5e1ff).into(), rgba(0xe2e8f0ff).into()),
            }
        }
    }

    fn swatch_color(self) -> Hsla {
        match self {
            Self::Aurora => rgba(0x7c3aedff).into(),
            Self::Ocean => rgba(0x0284c7ff).into(),
            Self::Ember => rgba(0xea580cff).into(),
            Self::Forest => rgba(0x16a34aff).into(),
            Self::Violet => rgba(0xa21cafff).into(),
            Self::Slate => rgba(0x475569ff).into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OutlineTarget {
    Block(usize),
    SourceOffset(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OutlineHeading {
    level: u8,
    title: String,
    target: OutlineTarget,
}

fn extract_outline_headings_from_doc(doc: &bezel_markdown::Doc) -> Vec<OutlineHeading> {
    doc.blocks
        .iter()
        .enumerate()
        .filter_map(|(ix, block)| match &block.kind {
            MdBlockKind::Heading { level, text } if (1..=3).contains(level) => {
                let title = text.text.trim();
                let label = if title.is_empty() {
                    format!("Untitled H{level}")
                } else {
                    title.to_string()
                };
                Some(OutlineHeading {
                    level: *level,
                    title: label,
                    target: OutlineTarget::Block(ix),
                })
            }
            _ => None,
        })
        .collect()
}

fn extract_outline_headings_from_source(source: &str) -> Vec<OutlineHeading> {
    let mut headings = Vec::new();
    let mut in_fence = false;
    let mut byte_offset: usize = 0;

    for raw_line in source.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence {
            let parsed = if let Some(rest) = trimmed.strip_prefix("### ") {
                Some((3u8, rest.trim()))
            } else if let Some(rest) = trimmed.strip_prefix("## ") {
                Some((2u8, rest.trim()))
            } else {
                trimmed.strip_prefix("# ").map(|rest| (1u8, rest.trim()))
            };
            if let Some((level, text)) = parsed {
                let title = if text.is_empty() {
                    format!("Untitled H{level}")
                } else {
                    text.to_string()
                };
                headings.push(OutlineHeading {
                    level,
                    title,
                    target: OutlineTarget::SourceOffset(byte_offset),
                });
            }
        }
        byte_offset = byte_offset.saturating_add(raw_line.len() + 1);
    }

    headings
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NoteIoOp {
    Save {
        path: PathBuf,
        meta: PageMeta,
        title: String,
        body: String,
    },
    Rename {
        old_path: PathBuf,
        meta: PageMeta,
        title: String,
        body: String,
    },
    SetPinned {
        path: PathBuf,
        pinned: bool,
    },
    Duplicate {
        source_path: PathBuf,
        snapshot: Option<(PageMeta, String, String)>,
        existing_filenames: Vec<String>,
        expected_gen: u64,
    },
    Delete {
        path: PathBuf,
    },
}

fn enqueue_save_op(
    queue: &mut VecDeque<NoteIoOp>,
    path: PathBuf,
    meta: PageMeta,
    title: String,
    body: String,
) {
    for op in queue.iter_mut().rev() {
        match op {
            NoteIoOp::Save {
                path: queued_path,
                meta: queued_meta,
                title: queued_title,
                body: queued_body,
            } if *queued_path == path => {
                *queued_meta = meta;
                *queued_title = title;
                *queued_body = body;
                return;
            }
            NoteIoOp::Rename { old_path, .. } if *old_path == path => break,
            NoteIoOp::Duplicate { source_path, .. } if *source_path == path => break,
            NoteIoOp::Delete { path: queued_path } if *queued_path == path => break,
            _ => {}
        }
    }
    queue.push_back(NoteIoOp::Save {
        path,
        meta,
        title,
        body,
    });
}

fn enqueue_rename_op(
    queue: &mut VecDeque<NoteIoOp>,
    old_path: PathBuf,
    meta: PageMeta,
    title: String,
    body: String,
) {
    let start_idx = queue
        .iter()
        .rposition(|op| {
            matches!(op, NoteIoOp::Delete { path } if path == &old_path)
                || matches!(
                    op,
                    NoteIoOp::Duplicate { source_path, .. } if source_path == &old_path
                )
        })
        .map(|idx| idx + 1)
        .unwrap_or(0);

    let mut idx = start_idx;
    let mut existing_rename_idx = None;
    while idx < queue.len() {
        match &queue[idx] {
            NoteIoOp::Save { path, .. } if path == &old_path => {
                queue.remove(idx);
                continue;
            }
            NoteIoOp::Rename { old_path: p, .. } if p == &old_path => {
                existing_rename_idx = Some(idx);
            }
            _ => {}
        }
        idx += 1;
    }

    if let Some(rename_idx) = existing_rename_idx
        && let Some(NoteIoOp::Rename {
            meta: queued_meta,
            title: queued_title,
            body: queued_body,
            ..
        }) = queue.get_mut(rename_idx)
    {
        *queued_meta = meta;
        *queued_title = title;
        *queued_body = body;
        return;
    }

    queue.push_back(NoteIoOp::Rename {
        old_path,
        meta,
        title,
        body,
    });
}

fn enqueue_set_pinned_op(queue: &mut VecDeque<NoteIoOp>, path: PathBuf, pinned: bool) {
    for op in queue.iter_mut().rev() {
        match op {
            NoteIoOp::Save {
                path: p,
                meta,
                ..
            } if *p == path => {
                meta.pinned = pinned;
                return;
            }
            NoteIoOp::Rename {
                old_path,
                meta,
                ..
            } if *old_path == path => {
                meta.pinned = pinned;
                return;
            }
            NoteIoOp::SetPinned {
                path: p,
                pinned: queued_pinned,
            } if *p == path => {
                *queued_pinned = pinned;
                return;
            }
            NoteIoOp::Duplicate { source_path, .. } if *source_path == path => break,
            NoteIoOp::Delete { path: p } if *p == path => return,
            _ => {}
        }
    }
    queue.push_back(NoteIoOp::SetPinned { path, pinned });
}

fn enqueue_duplicate_op(
    queue: &mut VecDeque<NoteIoOp>,
    source_path: PathBuf,
    snapshot: Option<(PageMeta, String, String)>,
    existing_filenames: Vec<String>,
    expected_gen: u64,
) {
    queue.push_back(NoteIoOp::Duplicate {
        source_path,
        snapshot,
        existing_filenames,
        expected_gen,
    });
}

fn enqueue_delete_op(queue: &mut VecDeque<NoteIoOp>, path: PathBuf) {
    let last_duplicate_idx = queue
        .iter()
        .rposition(|op| matches!(op, NoteIoOp::Duplicate { source_path, .. } if source_path == &path));
    let mut idx = 0;
    while idx < queue.len() {
        let before_duplicate = last_duplicate_idx.is_some_and(|dup_idx| idx < dup_idx);
        let should_drop = !before_duplicate
            && match &queue[idx] {
                NoteIoOp::Save { path: p, .. } => p == &path,
                NoteIoOp::Rename { old_path, .. } => old_path == &path,
                NoteIoOp::SetPinned { path: p, .. } => p == &path,
                NoteIoOp::Duplicate { .. } | NoteIoOp::Delete { .. } => false,
            };
        if should_drop {
            queue.remove(idx);
        } else {
            idx += 1;
        }
    }
    let already_queued = queue
        .iter()
        .any(|op| matches!(op, NoteIoOp::Delete { path: p } if p == &path));
    if !already_queued {
        queue.push_back(NoteIoOp::Delete { path });
    }
}

fn remap_queued_path(queue: &mut VecDeque<NoteIoOp>, old_path: &Path, new_path: &Path) {
    if old_path == new_path {
        return;
    }
    for op in queue.iter_mut() {
        match op {
            NoteIoOp::Save { path, .. } if path == old_path => {
                *path = new_path.to_path_buf();
            }
            NoteIoOp::Rename { old_path: p, .. } if p == old_path => {
                *p = new_path.to_path_buf();
            }
            NoteIoOp::SetPinned { path, .. } if path == old_path => {
                *path = new_path.to_path_buf();
            }
            NoteIoOp::Duplicate { source_path, .. } if source_path == old_path => {
                *source_path = new_path.to_path_buf();
            }
            NoteIoOp::Delete { path } if path == old_path => {
                *path = new_path.to_path_buf();
            }
            _ => {}
        }
    }
}

fn has_queued_write_for(queue: &VecDeque<NoteIoOp>, target: &Path) -> bool {
    queue.iter().any(|op| match op {
        NoteIoOp::Save { path, .. } => path == target,
        NoteIoOp::Rename { old_path, .. } => old_path == target,
        NoteIoOp::SetPinned { path, .. } => path == target,
        NoteIoOp::Duplicate { .. } | NoteIoOp::Delete { .. } => false,
    })
}

fn latest_pending_snapshot(
    in_flight: Option<&NoteIoOp>,
    queue: &VecDeque<NoteIoOp>,
    target: &Path,
) -> Option<(PageMeta, String, String)> {
    let mut pending_pinned_override: Option<bool> = None;
    for op in queue.iter().rev() {
        match op {
            NoteIoOp::Delete { path } if path == target => return None,
            NoteIoOp::SetPinned { path, pinned } if path == target => {
                if pending_pinned_override.is_none() {
                    pending_pinned_override = Some(*pinned);
                }
            }
            NoteIoOp::Save {
                path,
                meta,
                title,
                body,
            } if path == target => {
                let mut m = meta.clone();
                if let Some(p) = pending_pinned_override {
                    m.pinned = p;
                }
                return Some((m, title.clone(), body.clone()));
            }
            NoteIoOp::Rename {
                old_path,
                meta,
                title,
                body,
            } if old_path == target => {
                let mut m = meta.clone();
                if let Some(p) = pending_pinned_override {
                    m.pinned = p;
                }
                return Some((m, title.clone(), body.clone()));
            }
            _ => {}
        }
    }
    match in_flight {
        Some(NoteIoOp::Save {
            path,
            meta,
            title,
            body,
        }) if path == target => {
            let mut m = meta.clone();
            if let Some(p) = pending_pinned_override {
                m.pinned = p;
            }
            Some((m, title.clone(), body.clone()))
        }
        Some(NoteIoOp::Rename {
            old_path,
            meta,
            title,
            body,
        }) if old_path == target => {
            let mut m = meta.clone();
            if let Some(p) = pending_pinned_override {
                m.pinned = p;
            }
            Some((m, title.clone(), body.clone()))
        }
        _ => None,
    }
}

fn pending_pinned_override(
    in_flight: Option<&NoteIoOp>,
    queue: &VecDeque<NoteIoOp>,
    target: &Path,
) -> Option<bool> {
    for op in queue.iter().rev() {
        match op {
            NoteIoOp::Delete { path } if path == target => return None,
            NoteIoOp::SetPinned { path, pinned } if path == target => return Some(*pinned),
            NoteIoOp::Save { path, meta, .. } if path == target => return Some(meta.pinned),
            NoteIoOp::Rename { old_path, meta, .. } if old_path == target => {
                return Some(meta.pinned);
            }
            _ => {}
        }
    }
    match in_flight {
        Some(NoteIoOp::SetPinned { path, pinned }) if path == target => Some(*pinned),
        Some(NoteIoOp::Save { path, meta, .. }) if path == target => Some(meta.pinned),
        Some(NoteIoOp::Rename { old_path, meta, .. }) if old_path == target => Some(meta.pinned),
        _ => None,
    }
}

fn should_apply_open_result(
    current_generation: u64,
    request_generation: u64,
    dirty: bool,
    note_still_exists: bool,
) -> bool {
    current_generation == request_generation && !dirty && note_still_exists
}

fn execute_duplicate_note_op(
    root_dir: &Path,
    source_path: &Path,
    snapshot: Option<(PageMeta, String, String)>,
    existing_filenames: Vec<String>,
) -> Result<(NoteFileInfo, PageMeta, String), String> {
    let (mut meta, source_title, body) = match snapshot {
        Some(snapshot) => snapshot,
        None => load_note_with_meta(source_path).map_err(|e| e.to_string())?,
    };
    meta.pinned = false;

    let dir = notes_root(root_dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let mut known_filenames = existing_filenames;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && !known_filenames
                    .iter()
                    .any(|f| f.eq_ignore_ascii_case(name))
            {
                known_filenames.push(name.to_string());
            }
        }
    }

    let (dup_title, dup_filename) =
        duplicate_page_title_and_filename(&source_title, &known_filenames);
    let target_path = dir.join(dup_filename);
    let info = save_note_with_meta(&target_path, &meta, &dup_title, &body)
        .map_err(|e| e.to_string())?;
    Ok((info, meta, body))
}

struct FlushSyncOutcome {
    renames: Vec<(PathBuf, PathBuf)>,
    created: Vec<NoteFileInfo>,
    errors: Vec<String>,
}

/// Synchronously executes all queued note I/O operations in strict FIFO order,
/// remapping subsequent queued paths whenever a `Rename` succeeds.
/// Used strictly on shutdown / window close (`MarkdownEditorView::flush_sync`).
fn flush_note_io_queue_sync(
    root_dir: &Path,
    queue: &mut VecDeque<NoteIoOp>,
) -> FlushSyncOutcome {
    let mut renames = Vec::new();
    let mut created = Vec::new();
    let mut errors = Vec::new();

    while let Some(op) = queue.pop_front() {
        match op {
            NoteIoOp::Save {
                path,
                meta,
                title,
                body,
            } => {
                if let Err(err) = save_note_with_meta(&path, &meta, &title, &body) {
                    errors.push(format!("save {}: {err}", path.display()));
                }
            }
            NoteIoOp::Rename {
                old_path,
                meta,
                title,
                body,
            } => {
                if let Err(err) = save_note_with_meta(&old_path, &meta, &title, &body) {
                    errors.push(format!("save before rename {}: {err}", old_path.display()));
                    continue;
                }
                match rename_note_file(&old_path, &title) {
                    Ok(new_path) => {
                        remap_queued_path(queue, &old_path, &new_path);
                        renames.push((old_path, new_path));
                    }
                    Err(err) => {
                        errors.push(format!("rename {}: {err}", old_path.display()));
                    }
                }
            }
            NoteIoOp::SetPinned { path, pinned } => {
                if let Err(err) = set_note_pinned(&path, pinned) {
                    errors.push(format!("set_pinned {}: {err}", path.display()));
                }
            }
            NoteIoOp::Duplicate {
                source_path,
                snapshot,
                existing_filenames,
                ..
            } => match execute_duplicate_note_op(
                root_dir,
                &source_path,
                snapshot,
                existing_filenames,
            ) {
                Ok((info, _, _)) => created.push(info),
                Err(err) => {
                    errors.push(format!("duplicate {}: {err}", source_path.display()));
                }
            },
            NoteIoOp::Delete { path } => {
                if let Err(err) = delete_note(root_dir, &path) {
                    errors.push(format!("delete {}: {err}", path.display()));
                }
            }
        }
    }

    FlushSyncOutcome {
        renames,
        created,
        errors,
    }
}

struct InitialLoadResult {
    notes: Vec<NoteFileInfo>,
    active_path: Option<PathBuf>,
    meta: PageMeta,
    title: String,
    body: String,
    error: Option<String>,
}

/// Notion-class block Markdown workspace powered by `bezel_editor::Editor`,
/// wrapped in a `bezel.gallery` Notion page shell with collapsible sidebar,
/// cover banner, page icon, properties & tags strip, live Outline TOC,
/// `Page | Source` mode switching, and a strictly serialized FIFO async I/O queue.
pub struct MarkdownEditorView {
    pub pane_id: PaneId,
    pub root_dir: PathBuf,
    notes: Vec<NoteFileInfo>,
    active_note_path: Option<PathBuf>,
    active_meta: PageMeta,
    active_title: String,
    active_body: String,
    stats: NoteStats,
    outline: Vec<OutlineHeading>,
    picker_popup: Popup<PagePickerPopup>,
    inline_panel: Option<InlinePanel>,
    row_context_menu: ContextMenu<Self, PathBuf>,
    loading_initial: bool,
    sidebar_rail: RailVisibility,
    outline_rail: RailVisibility,
    pane_width_px: Rc<Cell<f32>>,
    sidebar_width_px: f32,
    outline_width_px: f32,
    dragging_split: Option<NotesSplitEdge>,
    search_query: String,
    pending_delete_path: Option<PathBuf>,
    save_state: SaveState,
    status_notice: Option<NoticeState>,
    dirty: bool,
    save_generation: u64,
    open_generation: u64,
    pending_focus_title_gen: Option<u64>,
    syncing_inputs: bool,
    renaming_path: Option<PathBuf>,
    debounce_task: Option<Task<()>>,
    io_queue: VecDeque<NoteIoOp>,
    io_in_flight: bool,
    in_flight_io_op: Option<NoteIoOp>,
    _io_task: Option<Task<()>>,
    _load_task: Option<Task<()>>,
    _aux_task: Option<Task<()>>,
    editor: Entity<Editor>,
    title_input: Entity<TextInput>,
    tag_input: Entity<TextInput>,
    search_input: Entity<TextInput>,
    page_scroll_handle: ScrollHandle,
    pub focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<MarkdownViewEvent> for MarkdownEditorView {}

impl Focusable for MarkdownEditorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MarkdownEditorView {
    pub fn new(
        pane_id: PaneId,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        ensure_bezel_editor_configured(cx);

        let focus_handle = cx.focus_handle();
        let page_scroll_handle = ScrollHandle::new();

        let editor_scroll = page_scroll_handle.clone();
        let notes_dir = notes_root(&root_dir);
        let editor = cx.new(|cx| {
            Editor::new("", cx)
                .with_chrome(Chrome::default())
                .with_placeholder("Type / for commands, or start writing…")
                .with_scroll(editor_scroll)
                .with_base(notes_dir)
        });

        let title_input = cx.new(|cx| {
            TextInput::new("Untitled Page", cx)
                .with_font_size(px(28.0))
                .with_font_weight(FontWeight::BOLD)
        });
        let tag_input = cx.new(|cx| TextInput::new("Tag name…", cx).with_font_size(px(11.5)));
        let search_input =
            cx.new(|cx| TextInput::new("Search pages…", cx).with_font_size(px(12.0)));

        let mut subscriptions = Vec::new();
        subscriptions.push(cx.observe_global::<AppThemeState>(|_, cx| cx.notify()));
        if cx.has_global::<BezelTheme>() {
            subscriptions.push(cx.observe_global::<BezelTheme>(|_, cx| cx.notify()));
        }
        subscriptions.push(cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            cx.emit(MarkdownViewEvent::Focused(this.pane_id));
        }));

        subscriptions.push(cx.subscribe_in(&editor, window, |this, _, event, _, cx| {
            match event {
                EditorEvent::Changed => this.on_editor_changed(cx),
                EditorEvent::ModeChanged(_) => {
                    this.refresh_outline(cx);
                    cx.notify();
                }
                EditorEvent::AnchorActivated(_) | EditorEvent::AnchorHovered(_) => {}
            }
        }));

        subscriptions.push(cx.subscribe_in(
            &title_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Changed => this.on_title_changed(cx),
                TextInputEvent::Submit => this.commit_title_rename(window, cx),
                TextInputEvent::Cancel if !this.dismiss_transient_popovers(window, cx) => {
                    window.focus(&this.focus_handle, cx);
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &tag_input,
            window,
            |this, _, event, window, cx| match event {
                TextInputEvent::Submit => this.commit_new_tag(window, cx),
                TextInputEvent::Cancel => {
                    this.inline_panel = None;
                    this.tag_input.update(cx, |input, cx| input.clear(cx));
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &search_input,
            window,
            |this, _, event, _, cx| match event {
                TextInputEvent::Changed => {
                    this.search_query = this.search_input.read(cx).value().trim().to_string();
                    cx.notify();
                }
                TextInputEvent::Cancel => {
                    this.clear_search(cx);
                }
                _ => {}
            },
        ));

        let mut view = Self {
            pane_id,
            root_dir,
            notes: Vec::new(),
            active_note_path: None,
            active_meta: PageMeta::default(),
            active_title: "Notes".to_string(),
            active_body: String::new(),
            stats: NoteStats::default(),
            outline: Vec::new(),
            picker_popup: Popup::default(),
            inline_panel: None,
            row_context_menu: ContextMenu::default(),
            loading_initial: true,
            sidebar_rail: RailVisibility::new(true),
            outline_rail: RailVisibility::new(false),
            pane_width_px: Rc::new(Cell::new(0.0)),
            sidebar_width_px: DEFAULT_SIDEBAR_WIDTH_PX,
            outline_width_px: DEFAULT_OUTLINE_WIDTH_PX,
            dragging_split: None,
            search_query: String::new(),
            pending_delete_path: None,
            save_state: SaveState::Saved,
            status_notice: None,
            dirty: false,
            save_generation: 0,
            open_generation: 0,
            pending_focus_title_gen: None,
            syncing_inputs: false,
            renaming_path: None,
            debounce_task: None,
            io_queue: VecDeque::new(),
            io_in_flight: false,
            in_flight_io_op: None,
            _io_task: None,
            _load_task: None,
            _aux_task: None,
            editor,
            title_input,
            tag_input,
            search_input,
            page_scroll_handle,
            focus_handle,
            _subscriptions: subscriptions,
        };

        view.load_initial_notes(cx);
        view
    }

    pub fn display_title(&self) -> SharedString {
        let title = if self.active_title.trim().is_empty() {
            "Untitled Page"
        } else {
            self.active_title.trim()
        };
        if self.dirty {
            SharedString::from(format!("notes · ● {title}"))
        } else {
            SharedString::from(format!("notes · {title}"))
        }
    }

    fn pane_seed(&self) -> u64 {
        let (hi, lo) = self.pane_id.0.as_u64_pair();
        hi ^ lo.rotate_left(17)
    }

    fn has_transient_popover(&self) -> bool {
        self.picker_popup.is_open()
            || self.row_context_menu.is_open()
            || self.inline_panel.is_some()
            || self.pending_delete_path.is_some()
    }

    fn toggle_inline_panel(
        &mut self,
        target: InlinePanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picker_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
        }
        if self.row_context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.row_context_menu, cx);
        }
        let was_adding_tag = self.inline_panel == Some(InlinePanel::AddTag);
        if self.inline_panel == Some(target) {
            self.inline_panel = None;
            if was_adding_tag {
                self.tag_input.update(cx, |input, cx| input.clear(cx));
                window.focus(&self.focus_handle, cx);
            }
        } else {
            self.inline_panel = Some(target);
        }
        cx.notify();
    }

    fn toggle_picker_popup(
        &mut self,
        target: PagePickerPopup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picker_popup.take_press_was_open() || self.picker_popup.as_open() == Some(&target) {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
            return;
        }
        if self.row_context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.row_context_menu, cx);
        }
        if self.inline_panel.take() == Some(InlinePanel::AddTag) {
            self.tag_input.update(cx, |input, cx| input.clear(cx));
            window.focus(&self.focus_handle, cx);
        }
        self.picker_popup.open(target);
        cx.notify();
    }

    fn dismiss_transient_popovers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = false;
        if self.picker_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
            changed = true;
        }
        if self.row_context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.row_context_menu, cx);
            window.focus(&self.focus_handle, cx);
            changed = true;
        }
        let was_adding_tag = self.inline_panel == Some(InlinePanel::AddTag);
        if self.inline_panel.take().is_some() {
            changed = true;
        }
        if self.pending_delete_path.take().is_some() {
            changed = true;
        }
        if was_adding_tag {
            self.tag_input.update(cx, |input, cx| input.clear(cx));
            window.focus(&self.focus_handle, cx);
        }
        if changed {
            cx.notify();
        }
        changed
    }

    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.editor.read(cx).focus_handle(cx);
        handle.focus(window, cx);
    }

    fn focus_editor_end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |ed, cx| {
            let end = MdSelection::all(ed.doc()).head;
            ed.select(MdSelection::at(end), cx);
            ed.focus_handle(cx).focus(window, cx);
        });
    }

    fn set_editor_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_transient_popovers(window, cx);
        self.editor.update(cx, |ed, cx| {
            ed.set_mode(mode, cx);
            ed.focus_handle(cx).focus(window, cx);
        });
        self.refresh_outline(cx);
        cx.notify();
    }

    fn set_notice(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status_notice = Some(NoticeState {
            message: message.into(),
        });
        cx.notify();
    }

    fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        self.status_notice = None;
        cx.notify();
    }

    fn refresh_outline(&mut self, cx: &App) {
        let ed = self.editor.read(cx);
        self.outline = match ed.mode() {
            Mode::Blocks => extract_outline_headings_from_doc(ed.doc()),
            Mode::Source => extract_outline_headings_from_source(&self.active_body),
        };
    }

    fn jump_to_outline_heading(
        &mut self,
        heading_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(heading) = self.outline.get(heading_idx).cloned() else {
            return;
        };
        self.editor.update(cx, |ed, cx| {
            let cursor = match (ed.mode(), heading.target) {
                (Mode::Blocks, OutlineTarget::Block(block)) => MdCursor::new(block, MdPart::Body, 0),
                (Mode::Source, OutlineTarget::SourceOffset(offset)) => {
                    MdCursor::new(0, MdPart::Code, offset)
                }
                _ => MdCursor::default(),
            };
            ed.select_to_top(MdSelection::at(cursor), cx);
            ed.focus_handle(cx).focus(window, cx);
        });
    }

    fn load_initial_notes(&mut self, cx: &mut Context<Self>) {
        self.open_generation = self.open_generation.wrapping_add(1);
        let my_gen = self.open_generation;
        let root_dir = self.root_dir.clone();

        self._load_task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let mut notes = list_notes(&root_dir);
                    if let Some(first) = notes.first() {
                        let path = first.path.clone();
                        match load_note_with_meta(&path) {
                            Ok((meta, title, body)) => InitialLoadResult {
                                notes,
                                active_path: Some(path),
                                meta,
                                title,
                                body,
                                error: None,
                            },
                            Err(err) => InitialLoadResult {
                                notes,
                                active_path: None,
                                meta: PageMeta::default(),
                                title: "Notes".to_string(),
                                body: String::new(),
                                error: Some(format!("Failed to load note: {err}")),
                            },
                        }
                    } else {
                        let starter_meta = PageMeta {
                            icon: Some("📝".to_string()),
                            cover: Some("aurora".to_string()),
                            pinned: false,
                            tags: vec!["welcome".to_string()],
                        };
                        match create_note_with_meta(
                            &root_dir,
                            &starter_meta,
                            "Workspace Notes",
                            starter_welcome_body(),
                        ) {
                            Ok((info, body)) => {
                                let path = info.path.clone();
                                let title = info.title.clone();
                                notes.push(info);
                                InitialLoadResult {
                                    notes,
                                    active_path: Some(path),
                                    meta: starter_meta,
                                    title,
                                    body,
                                    error: None,
                                }
                            }
                            Err(err) => InitialLoadResult {
                                notes,
                                active_path: None,
                                meta: PageMeta::default(),
                                title: "Notes".to_string(),
                                body: String::new(),
                                error: Some(format!("Failed to create starter note: {err}")),
                            },
                        }
                    }
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                if view.open_generation != my_gen || view.dirty {
                    return;
                }
                view.loading_initial = false;
                view.notes = loaded.notes;
                view.active_note_path = loaded.active_path;
                view.active_meta = loaded.meta;
                view.active_title = loaded.title;
                view.active_body = loaded.body;
                view.dirty = false;
                view.save_state = SaveState::Saved;
                view.status_notice = loaded.error.map(|message| NoticeState { message });
                view.sync_inputs_from_state(cx);
                cx.notify();
            });
        }));
    }

    fn sync_inputs_from_state(&mut self, cx: &mut Context<Self>) {
        self.syncing_inputs = true;
        let title = self.active_title.clone();
        let body = self.active_body.clone();
        self.title_input.update(cx, |input, cx| {
            input.set_value(title, cx);
        });
        let document = self.editor.read(cx).document().clone();
        document.update(cx, |doc, cx| {
            doc.reload(&body, cx);
        });
        self.syncing_inputs = false;
        self.stats = compute_note_stats(&self.active_body);
        self.refresh_outline(cx);
        self.page_scroll_handle.set_offset(point(px(0.0), px(0.0)));
    }

    fn on_title_changed(&mut self, cx: &mut Context<Self>) {
        if self.syncing_inputs || self.active_note_path.is_none() {
            return;
        }
        self.active_title = self.title_input.read(cx).value().to_string();
        self.update_active_note_info_in_memory(cx);
        self.mark_dirty_and_schedule_save(cx);
    }

    fn on_editor_changed(&mut self, cx: &mut Context<Self>) {
        if self.syncing_inputs || self.active_note_path.is_none() {
            return;
        }
        let next_body = self.editor.read(cx).source();
        self.stats = compute_note_stats(&next_body);
        if next_body == self.active_body {
            self.refresh_outline(cx);
            cx.notify();
            return;
        }
        self.active_body = next_body;
        self.refresh_outline(cx);
        self.update_active_note_info_in_memory(cx);
        self.mark_dirty_and_schedule_save(cx);
    }

    fn update_active_note_info_in_memory(&mut self, cx: &App) {
        let Some(path) = self.active_note_path.clone() else {
            return;
        };
        let mut info = build_note_info_with_meta(
            path,
            &self.active_meta,
            &self.active_title,
            &self.active_body,
            current_unix_secs(),
        );
        let editor = self.editor.read(cx);
        if editor.mode() == Mode::Blocks {
            info.block_count = editor.doc().blocks.len().max(1);
        }
        self.upsert_note_info(info, false);
    }

    fn upsert_note_info(&mut self, info: NoteFileInfo, move_to_front: bool) {
        if let Some(pos) = self.notes.iter().position(|n| n.path == info.path) {
            if move_to_front && pos > 0 {
                self.notes.remove(pos);
                self.notes.insert(0, info);
            } else if let Some(slot) = self.notes.get_mut(pos) {
                *slot = info;
            }
        } else {
            self.notes.insert(0, info);
        }
    }

    fn mark_dirty_and_schedule_save(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.save_state = SaveState::Pending;
        self.save_generation = self.save_generation.wrapping_add(1);
        let save_gen = self.save_generation;

        self.debounce_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SAVE_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.save_generation == save_gen {
                    view.flush_active_note_save(cx);
                }
            });
        }));
        cx.notify();
    }

    fn flush_active_note_save(&mut self, cx: &mut Context<Self>) {
        self.debounce_task = None;
        let Some(path) = self.active_note_path.clone() else {
            return;
        };
        if !self.dirty && !matches!(self.save_state, SaveState::Failed(_)) {
            return;
        }

        let meta = self.active_meta.clone();
        let title = self.active_title.clone();
        let body = self.active_body.clone();
        self.save_generation = self.save_generation.wrapping_add(1);
        self.dirty = false;
        self.save_state = SaveState::Saving;

        enqueue_save_op(&mut self.io_queue, path, meta, title, body);
        cx.notify();
        self.drain_io_queue(cx);
    }

    /// Synchronously flushes any dirty active note buffer and drains pending `NoteIoOp`s in order.
    /// Called during `⌘Q` / window close so pending debounced edits are never lost.
    pub fn flush_sync(&mut self, cx: &mut Context<Self>) {
        self.debounce_task = None;
        if let Some(path) = self.active_note_path.clone()
            && (self.dirty || matches!(self.save_state, SaveState::Failed(_)))
        {
            let meta = self.active_meta.clone();
            let title = self.active_title.clone();
            let body = self.active_body.clone();
            self.save_generation = self.save_generation.wrapping_add(1);
            self.dirty = false;
            enqueue_save_op(&mut self.io_queue, path, meta, title, body);
        }

        if let Some(in_flight) = self.in_flight_io_op.take() {
            let should_requeue = match &in_flight {
                NoteIoOp::Save { path, .. } => !has_queued_write_for(&self.io_queue, path),
                NoteIoOp::Rename { old_path, .. } => old_path.exists(),
                NoteIoOp::SetPinned { path, .. } => path.exists(),
                NoteIoOp::Duplicate {
                    source_path,
                    snapshot,
                    ..
                } => snapshot.is_some() || source_path.exists(),
                NoteIoOp::Delete { path } => path.exists(),
            };
            if should_requeue {
                self.io_queue.push_front(in_flight);
            }
        }
        self._io_task = None;
        self.io_in_flight = false;
        self.renaming_path = None;

        if self.io_queue.is_empty() {
            return;
        }

        let outcome = flush_note_io_queue_sync(&self.root_dir, &mut self.io_queue);
        for (old_path, new_path) in outcome.renames {
            if self.active_note_path.as_ref() == Some(&old_path) {
                self.active_note_path = Some(new_path.clone());
            }
            if let Some(slot) = self.notes.iter_mut().find(|n| n.path == old_path) {
                slot.path = new_path;
            }
        }
        for info in outcome.created {
            self.upsert_note_info(info, true);
        }

        if outcome.errors.is_empty() {
            self.save_state = SaveState::Saved;
            self.status_notice = None;
        } else {
            for err in &outcome.errors {
                tracing::warn!("Failed to flush markdown note on shutdown: {err}");
            }
            self.save_state = SaveState::Failed(outcome.errors.join("; "));
        }
        cx.notify();
    }

    fn commit_title_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old_path) = self.active_note_path.clone() else {
            return;
        };

        // Move focus cleanly into `bezel_editor::Editor` after pressing Enter on the title.
        self.focus_editor(window, cx);

        let meta = self.active_meta.clone();
        let title = self.active_title.clone();
        let body = self.active_body.clone();
        self.debounce_task = None;
        self.save_generation = self.save_generation.wrapping_add(1);
        self.dirty = false;
        self.save_state = SaveState::Saving;

        enqueue_rename_op(&mut self.io_queue, old_path, meta, title, body);
        cx.notify();
        self.drain_io_queue(cx);
    }

    fn drain_io_queue(&mut self, cx: &mut Context<Self>) {
        if self.io_in_flight {
            return;
        }
        let Some(op) = self.io_queue.pop_front() else {
            self._io_task = None;
            return;
        };

        self.io_in_flight = true;
        self.in_flight_io_op = Some(op.clone());

        match op {
            NoteIoOp::Save {
                path,
                meta,
                title,
                body,
            } => {
                let bg_path = path.clone();
                self._io_task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            save_note_with_meta(&bg_path, &meta, &title, &body)
                                .map_err(|e| e.to_string())
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.io_in_flight = false;
                        view.in_flight_io_op = None;

                        match result {
                            Ok(updated_info) => {
                                if let Some(slot) =
                                    view.notes.iter_mut().find(|n| n.path == path)
                                {
                                    let is_active_dirty = view.active_note_path.as_ref()
                                        == Some(&path)
                                        && view.dirty;
                                    if !is_active_dirty
                                        && !has_queued_write_for(&view.io_queue, &path)
                                    {
                                        *slot = updated_info;
                                    }
                                }
                                if view.active_note_path.as_ref() == Some(&path) {
                                    if view.dirty {
                                        view.save_state = SaveState::Pending;
                                    } else if has_queued_write_for(&view.io_queue, &path) {
                                        view.save_state = SaveState::Saving;
                                    } else {
                                        view.save_state = SaveState::Saved;
                                        view.status_notice = None;
                                    }
                                }
                            }
                            Err(err) => {
                                if view.active_note_path.as_ref() == Some(&path) {
                                    view.dirty = true;
                                    view.save_state = SaveState::Failed(err.clone());
                                }
                                view.status_notice = Some(NoticeState {
                                    message: format!("Failed to save note: {err}"),
                                });
                            }
                        }

                        cx.notify();
                        view.drain_io_queue(cx);
                    });
                }));
            }
            NoteIoOp::Rename {
                old_path,
                meta,
                title,
                body,
            } => {
                self.renaming_path = Some(old_path.clone());
                let bg_old_path = old_path.clone();
                self._io_task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            save_note_with_meta(&bg_old_path, &meta, &title, &body)
                                .map_err(|e| e.to_string())?;
                            let new_path = rename_note_file(&bg_old_path, &title)
                                .map_err(|e| e.to_string())?;
                            let updated = build_note_info_with_meta(
                                new_path.clone(),
                                &meta,
                                &title,
                                &body,
                                current_unix_secs(),
                            );
                            Ok::<(PathBuf, NoteFileInfo), String>((new_path, updated))
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.io_in_flight = false;
                        view.in_flight_io_op = None;
                        if view.renaming_path.as_ref() == Some(&old_path) {
                            view.renaming_path = None;
                        }

                        match result {
                            Ok((new_path, updated_info)) => {
                                remap_queued_path(&mut view.io_queue, &old_path, &new_path);
                                if view.pending_delete_path.as_ref() == Some(&old_path) {
                                    view.pending_delete_path = Some(new_path.clone());
                                }
                                if view.row_context_menu.key() == Some(&old_path) {
                                    ContextMenu::close(view, |v| &mut v.row_context_menu, cx);
                                }
                                if let Some(slot) =
                                    view.notes.iter_mut().find(|n| n.path == old_path)
                                {
                                    let is_active_dirty = view.active_note_path.as_ref()
                                        == Some(&old_path)
                                        && view.dirty;
                                    if is_active_dirty
                                        || has_queued_write_for(&view.io_queue, &new_path)
                                    {
                                        slot.path = new_path.clone();
                                        slot.slug = updated_info.slug;
                                    } else {
                                        *slot = updated_info;
                                    }
                                }
                                if view.active_note_path.as_ref() == Some(&old_path) {
                                    view.active_note_path = Some(new_path.clone());
                                    if view.dirty {
                                        view.save_state = SaveState::Pending;
                                    } else if has_queued_write_for(&view.io_queue, &new_path) {
                                        view.save_state = SaveState::Saving;
                                    } else {
                                        view.save_state = SaveState::Saved;
                                        view.status_notice = None;
                                    }
                                }
                            }
                            Err(err) => {
                                if view.active_note_path.as_ref() == Some(&old_path) {
                                    view.dirty = true;
                                    view.save_state = SaveState::Failed(err.clone());
                                }
                                view.status_notice = Some(NoticeState {
                                    message: format!("Failed to rename note: {err}"),
                                });
                            }
                        }

                        cx.notify();
                        view.drain_io_queue(cx);
                    });
                }));
            }
            NoteIoOp::SetPinned { path, pinned } => {
                let bg_path = path.clone();
                self._io_task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            set_note_pinned(&bg_path, pinned).map_err(|e| e.to_string())
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.io_in_flight = false;
                        view.in_flight_io_op = None;

                        match result {
                            Ok(updated_info) => {
                                if let Some(slot) =
                                    view.notes.iter_mut().find(|n| n.path == path)
                                    && !has_queued_write_for(&view.io_queue, &path)
                                {
                                    let is_active_dirty = view.active_note_path.as_ref()
                                        == Some(&path)
                                        && view.dirty;
                                    if !is_active_dirty {
                                        *slot = updated_info;
                                    }
                                }
                            }
                            Err(err) => {
                                view.status_notice = Some(NoticeState {
                                    message: format!("Failed to update favorite: {err}"),
                                });
                            }
                        }

                        cx.notify();
                        view.drain_io_queue(cx);
                    });
                }));
            }
            NoteIoOp::Duplicate {
                source_path,
                snapshot,
                existing_filenames,
                expected_gen,
            } => {
                let root_dir = self.root_dir.clone();
                self._io_task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            execute_duplicate_note_op(
                                &root_dir,
                                &source_path,
                                snapshot,
                                existing_filenames,
                            )
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.io_in_flight = false;
                        view.in_flight_io_op = None;

                        match result {
                            Ok((info, meta, body)) => {
                                let path = info.path.clone();
                                let title = info.title.clone();
                                // Always register the duplicated page so it is never orphaned from the sidebar.
                                view.upsert_note_info(info, true);
                                if view.open_generation == expected_gen {
                                    if view.dirty {
                                        view.flush_active_note_save(cx);
                                    }
                                    view.active_note_path = Some(path);
                                    view.active_meta = meta;
                                    view.active_title = title;
                                    view.active_body = body;
                                    view.dirty = false;
                                    view.save_state = SaveState::Saved;
                                    view.status_notice = None;
                                    view.sync_inputs_from_state(cx);
                                    view.pending_focus_title_gen = Some(expected_gen);
                                }
                            }
                            Err(err) => {
                                view.set_notice(format!("Failed to duplicate page: {err}"), cx);
                            }
                        }

                        cx.notify();
                        view.drain_io_queue(cx);
                    });
                }));
            }
            NoteIoOp::Delete { path } => {
                let root_dir = self.root_dir.clone();
                let bg_path = path.clone();
                self._io_task = Some(cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            delete_note(&root_dir, &bg_path).map_err(|e| e.to_string())
                        })
                        .await;

                    let _ = this.update(cx, |view, cx| {
                        view.io_in_flight = false;
                        view.in_flight_io_op = None;
                        if view.renaming_path.as_ref() == Some(&path) {
                            view.renaming_path = None;
                        }
                        if let Err(err) = result {
                            view.status_notice = Some(NoticeState {
                                message: format!("Failed to delete note: {err}"),
                            });
                        }
                        cx.notify();
                        view.drain_io_queue(cx);
                    });
                }));
            }
        }
    }

    fn open_note(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_transient_popovers(window, cx);
        if self.active_note_path.as_ref() == Some(&path) {
            cx.notify();
            return;
        }

        // Always cancel any pending debounce timer and flush dirty edits before switching notes.
        self.debounce_task = None;
        self.flush_active_note_save(cx);

        self.open_generation = self.open_generation.wrapping_add(1);
        let my_gen = self.open_generation;

        if let Some((meta, title, body)) =
            latest_pending_snapshot(self.in_flight_io_op.as_ref(), &self.io_queue, &path)
        {
            self.active_note_path = Some(path);
            self.active_meta = meta;
            self.active_title = title;
            self.active_body = body;
            self.dirty = false;
            self.save_state = SaveState::Saving;
            self.status_notice = None;
            self.sync_inputs_from_state(cx);
            cx.notify();
            return;
        }

        let initial_pinned_override =
            pending_pinned_override(self.in_flight_io_op.as_ref(), &self.io_queue, &path);
        let bg_path = path.clone();
        self._load_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_note_with_meta(&bg_path).map_err(|e| e.to_string()) })
                .await;

            let _ = this.update(cx, |view, cx| {
                let note_exists = view.notes.iter().any(|n| n.path == path);
                if !should_apply_open_result(view.open_generation, my_gen, view.dirty, note_exists)
                {
                    return;
                }
                match result {
                    Ok((mut meta, title, body)) => {
                        if let Some(pinned) = pending_pinned_override(
                            view.in_flight_io_op.as_ref(),
                            &view.io_queue,
                            &path,
                        )
                        .or_else(|| {
                            initial_pinned_override.and_then(|_| {
                                view.notes
                                    .iter()
                                    .find(|n| n.path == path)
                                    .map(|n| n.pinned)
                            })
                        })
                        .or(initial_pinned_override)
                        {
                            meta.pinned = pinned;
                        }
                        view.active_note_path = Some(path.clone());
                        view.active_meta = meta;
                        view.active_title = title;
                        view.active_body = body;
                        view.dirty = false;
                        view.save_state = SaveState::Saved;
                        view.status_notice = None;
                        view.sync_inputs_from_state(cx);
                        cx.notify();
                    }
                    Err(err) => {
                        view.set_notice(format!("Failed to load note: {err}"), cx);
                    }
                }
            });
        }));
    }

    fn create_new_note_with(
        &mut self,
        title: String,
        meta: PageMeta,
        initial_body: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_transient_popovers(window, cx);
        self.debounce_task = None;
        self.flush_active_note_save(cx);

        self.open_generation = self.open_generation.wrapping_add(1);
        let my_gen = self.open_generation;
        let root_dir = self.root_dir.clone();

        self._load_task = Some(cx.spawn_in(window, async move |this, cx| {
            let bg_meta = meta.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    create_note_with_meta(&root_dir, &bg_meta, &title, &initial_body)
                        .map_err(|e| e.to_string())
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                if view.open_generation != my_gen {
                    return;
                }
                match result {
                    Ok((info, body)) => {
                        if view.dirty {
                            view.flush_active_note_save(cx);
                        }
                        let path = info.path.clone();
                        let title = info.title.clone();
                        view.upsert_note_info(info, true);
                        view.active_note_path = Some(path);
                        view.active_meta = meta;
                        view.active_title = title;
                        view.active_body = body;
                        view.dirty = false;
                        view.save_state = SaveState::Saved;
                        view.status_notice = None;
                        view.sync_inputs_from_state(cx);
                        view.title_input.update(cx, |input, cx| {
                            input.focus(window, cx);
                            input.select_all_text(cx);
                        });
                        cx.notify();
                    }
                    Err(err) => {
                        view.set_notice(format!("Failed to create note: {err}"), cx);
                    }
                }
            });
        }));
    }

    fn create_new_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_title = if self
            .notes
            .iter()
            .any(|n| n.title.eq_ignore_ascii_case("Untitled Page"))
        {
            format!("Page {}", self.notes.len() + 1)
        } else {
            "Untitled Page".to_string()
        };
        self.create_new_note_with(default_title, PageMeta::default(), String::new(), window, cx);
    }

    fn create_note_from_template(
        &mut self,
        name: &str,
        icon_emoji: &str,
        cover_key: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let meta = PageMeta {
            icon: Some(icon_emoji.to_string()),
            cover: Some(cover_key.to_string()),
            pinned: false,
            tags: Vec::new(),
        };
        self.create_new_note_with(name.to_string(), meta, body.to_string(), window, cx);
    }

    fn toggle_note_pinned(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.active_note_path.as_ref() == Some(&path) {
            self.active_meta.pinned = !self.active_meta.pinned;
            self.update_active_note_info_in_memory(cx);
            self.mark_dirty_and_schedule_save(cx);
            return;
        }
        let Some(slot) = self.notes.iter_mut().find(|n| n.path == path) else {
            return;
        };
        slot.pinned = !slot.pinned;
        let next_pinned = slot.pinned;
        enqueue_set_pinned_op(&mut self.io_queue, path, next_pinned);
        cx.notify();
        self.drain_io_queue(cx);
    }

    fn request_delete_note(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.pending_delete_path.as_ref() == Some(&path) {
            self.pending_delete_path = None;
        } else {
            self.pending_delete_path = Some(path);
        }
        cx.notify();
    }

    fn request_delete_note_confirm(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.pending_delete_path = Some(path);
        cx.notify();
    }

    fn open_note_row_context_menu(
        &mut self,
        note_path: PathBuf,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.picker_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
        }
        let pinned = if self.active_note_path.as_ref() == Some(&note_path) {
            self.active_meta.pinned
        } else {
            self.notes
                .iter()
                .find(|n| n.path == note_path)
                .is_some_and(|n| n.pinned)
        };
        let pin_label = if pinned {
            "Unpin Favorite"
        } else {
            "Pin Favorite"
        };

        let items = vec![
            MenuItem::action(pin_label).with_icon(glyph::Star),
            MenuItem::action("Duplicate Page").with_icon(glyph::CopyPlus),
            MenuItem::action("Copy Path").with_icon(glyph::Copy),
            MenuItem::action("Send to Agent").with_icon(glyph::Sparkles),
            MenuItem::Separator,
            MenuItem::action("Delete Page").with_icon(glyph::Trash),
        ];

        let actions = [
            Some(NoteRowMenuAction::TogglePin),
            Some(NoteRowMenuAction::Duplicate),
            Some(NoteRowMenuAction::CopyPath),
            Some(NoteRowMenuAction::SendToAgent),
            None,
            Some(NoteRowMenuAction::Delete),
        ];

        let captured_path = note_path.clone();
        self.row_context_menu.open(
            note_path,
            Place::At(position),
            items,
            move |view: &mut MarkdownEditorView, menu_path: &[usize], window, cx| {
                let Some(&idx) = menu_path.first() else {
                    return;
                };
                let Some(Some(action)) = actions.get(idx).copied() else {
                    return;
                };
                match action {
                    NoteRowMenuAction::TogglePin => {
                        view.toggle_note_pinned(captured_path.clone(), cx);
                    }
                    NoteRowMenuAction::Duplicate => {
                        view.duplicate_note(captured_path.clone(), window, cx);
                    }
                    NoteRowMenuAction::CopyPath => {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            captured_path.display().to_string(),
                        ));
                    }
                    NoteRowMenuAction::SendToAgent => {
                        view.send_note_path_to_agent(captured_path.clone(), cx);
                    }
                    NoteRowMenuAction::Delete => {
                        view.request_delete_note_confirm(captured_path.clone(), cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    fn duplicate_note(&mut self, source_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_transient_popovers(window, cx);
        self.debounce_task = None;
        self.flush_active_note_save(cx);

        self.open_generation = self.open_generation.wrapping_add(1);
        let expected_gen = self.open_generation;

        let existing_filenames: Vec<String> = self
            .notes
            .iter()
            .filter_map(|n| {
                n.path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_string())
            })
            .collect();

        let snapshot = if self.active_note_path.as_ref() == Some(&source_path) {
            Some((
                self.active_meta.clone(),
                self.active_title.clone(),
                self.active_body.clone(),
            ))
        } else {
            latest_pending_snapshot(self.in_flight_io_op.as_ref(), &self.io_queue, &source_path)
        };

        enqueue_duplicate_op(
            &mut self.io_queue,
            source_path,
            snapshot,
            existing_filenames,
            expected_gen,
        );
        cx.notify();
        self.drain_io_queue(cx);
    }

    fn confirm_delete_note(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending_delete_path = None;
        let deleting_active = self.active_note_path.as_ref() == Some(&path);
        if deleting_active {
            self.debounce_task = None;
            self.dirty = false;
            self.save_state = SaveState::Saved;
        }
        if self.renaming_path.as_ref() == Some(&path) {
            self.renaming_path = None;
        }
        self.notes.retain(|n| n.path != path);

        enqueue_delete_op(&mut self.io_queue, path);
        self.drain_io_queue(cx);

        if deleting_active {
            if let Some(next_path) = self.notes.first().map(|n| n.path.clone()) {
                self.active_note_path = None;
                self.open_note(next_path, window, cx);
            } else {
                self.open_generation = self.open_generation.wrapping_add(1);
                self.active_note_path = None;
                self.active_meta = PageMeta::default();
                self.active_title = "Notes".to_string();
                self.active_body.clear();
                self.sync_inputs_from_state(cx);
                cx.notify();
            }
        } else {
            cx.notify();
        }
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search_query.clear();
        self.search_input.update(cx, |input, cx| input.clear(cx));
        cx.notify();
    }

    // --- Page Metadata Helpers ---

    fn set_page_icon(&mut self, icon_emoji: Option<String>, cx: &mut Context<Self>) {
        let anchor_changes = self.active_meta.icon.is_some() != icon_emoji.is_some();
        self.active_meta.icon = icon_emoji;
        if anchor_changes {
            self.picker_popup.close();
        } else {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
        }
        self.update_active_note_info_in_memory(cx);
        self.mark_dirty_and_schedule_save(cx);
    }

    fn set_page_cover(&mut self, cover: Option<String>, cx: &mut Context<Self>) {
        let anchor_changes = self.active_meta.cover.is_some() != cover.is_some();
        self.active_meta.cover = cover;
        if anchor_changes {
            self.picker_popup.close();
        } else {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
        }
        self.update_active_note_info_in_memory(cx);
        self.mark_dirty_and_schedule_save(cx);
    }

    fn toggle_active_favorite(&mut self, cx: &mut Context<Self>) {
        if self.active_note_path.is_none() {
            return;
        }
        self.active_meta.pinned = !self.active_meta.pinned;
        self.update_active_note_info_in_memory(cx);
        self.mark_dirty_and_schedule_save(cx);
    }

    fn start_adding_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker_popup.is_open() {
            popover::close_popup(self, cx, |v| &mut v.picker_popup);
        }
        if self.row_context_menu.is_open() {
            ContextMenu::close(self, |v| &mut v.row_context_menu, cx);
        }
        self.inline_panel = Some(InlinePanel::AddTag);
        self.tag_input.update(cx, |input, cx| {
            input.clear(cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn commit_new_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.tag_input.read(cx).value().trim().to_string();
        self.inline_panel = None;
        self.tag_input.update(cx, |input, cx| input.clear(cx));
        window.focus(&self.focus_handle, cx);
        if raw.is_empty() {
            cx.notify();
            return;
        }
        for part in raw.split(',') {
            let tag = part.trim().to_string();
            if !tag.is_empty()
                && !self
                    .active_meta
                    .tags
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&tag))
            {
                self.active_meta.tags.push(tag);
            }
        }
        self.update_active_note_info_in_memory(cx);
        self.mark_dirty_and_schedule_save(cx);
    }

    fn remove_tag(&mut self, tag_idx: usize, cx: &mut Context<Self>) {
        if tag_idx < self.active_meta.tags.len() {
            self.active_meta.tags.remove(tag_idx);
            self.update_active_note_info_in_memory(cx);
            self.mark_dirty_and_schedule_save(cx);
        }
    }

    fn emit_send_to_agent(&self, meta: &PageMeta, title: &str, body: &str, cx: &mut Context<Self>) {
        let markdown = compose_note_markdown_with_meta(meta, title, body);
        let prompt = format!(
            "Review and act on this Markdown note (\"{}\"):\n\n{}",
            title.trim(),
            markdown
        );
        cx.emit(MarkdownViewEvent::SendToAgent {
            cwd: self.root_dir.clone(),
            prompt,
        });
    }

    fn send_note_to_agent(&mut self, cx: &mut Context<Self>) {
        if self.active_note_path.is_none() {
            return;
        }
        self.flush_active_note_save(cx);
        let meta = self.active_meta.clone();
        let title = self.active_title.clone();
        let body = self.active_body.clone();
        self.emit_send_to_agent(&meta, &title, &body, cx);
    }

    fn send_note_path_to_agent(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.active_note_path.as_ref() == Some(&path) {
            self.send_note_to_agent(cx);
            return;
        }
        if let Some((meta, title, body)) =
            latest_pending_snapshot(self.in_flight_io_op.as_ref(), &self.io_queue, &path)
        {
            self.emit_send_to_agent(&meta, &title, &body, cx);
            return;
        }
        self._aux_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_note_with_meta(&path).map_err(|e| e.to_string()) })
                .await;

            let _ = this.update(cx, |view, cx| match result {
                Ok((meta, title, body)) => view.emit_send_to_agent(&meta, &title, &body, cx),
                Err(err) => {
                    view.set_notice(format!("Failed to load page for agent: {err}"), cx);
                }
            });
        }));
    }

    fn handle_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let has_cmd = ks.modifiers.platform || ks.modifiers.control;

        // Cmd+S / Ctrl+S immediately flushes saves from anywhere in the Notes pane.
        if has_cmd && !ks.modifiers.shift && !ks.modifiers.alt && ks.key.eq_ignore_ascii_case("s")
        {
            self.flush_active_note_save(cx);
            cx.stop_propagation();
            return;
        }

        // Only stop Esc propagation when dismissing our own transient popover, context menu,
        // or delete confirm (preserving ADR-005 Tier 1 exit and `bezel_editor`'s own dismissal).
        if ks.key == "escape"
            && self.has_transient_popover()
            && self.dismiss_transient_popovers(window, cx)
        {
            cx.stop_propagation();
        }
    }

    // --- Render Helpers (`bezel.gallery` Notion Page Chrome) ---

    fn render_top_bar(
        &self,
        bt: &BezelTheme,
        show_sidebar: bool,
        show_outline: bool,
        has_active_note: bool,
        viewport_width_px: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_seed = self.pane_seed();
        let mode = self.editor.read(cx).mode();
        let mode_idx = match mode {
            Mode::Blocks => 0,
            Mode::Source => 1,
        };

        let page_title: SharedString = if !has_active_note {
            "Notes".into()
        } else if self.active_title.trim().is_empty() {
            "Untitled Page".into()
        } else {
            self.active_title.trim().to_string().into()
        };

        let save_indicator: Option<AnyElement> = has_active_note.then(|| match &self.save_state {
            SaveState::Saved => div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(5.0))
                .px(px(6.0))
                .text_style(TextStyle::Caption)
                .text_color(bt.text_faint)
                .child(status_dot(bt.success.opacity(0.75)))
                .child("Saved")
                .into_any_element(),
            SaveState::Pending => bt
                .ghost(("md-save-pending", pane_seed))
                .flex_none()
                .gap(px(5.0))
                .px(px(6.0))
                .py(px(2.0))
                .text_style(TextStyle::Caption)
                .text_color(bt.warning)
                .tooltip(|window, cx| Tooltip::with_keystroke("Save now", "⌘S", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.flush_active_note_save(cx);
                }))
                .child(status_dot(bt.warning))
                .child("Unsaved")
                .into_any_element(),
            SaveState::Saving => {
                let label = if self.active_note_path.is_some()
                    && self.renaming_path == self.active_note_path
                {
                    "Renaming…"
                } else {
                    "Saving…"
                };
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(6.0))
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_muted)
                    .child(status_dot(bt.text_muted))
                    .child(label)
                    .into_any_element()
            }
            SaveState::Failed(_) => bt
                .ghost(("md-save-retry", pane_seed))
                .flex_none()
                .gap(px(5.0))
                .px(px(6.0))
                .py(px(2.0))
                .text_style(TextStyle::Caption)
                .text_color(bt.danger)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dirty = true;
                    this.flush_active_note_save(cx);
                }))
                .child(status_dot(bt.danger))
                .child("Save failed · Retry")
                .into_any_element(),
        });

        let sidebar_btn = bt
            .ghost(("md-sidebar-toggle", pane_seed))
            .size(px(26.0))
            .justify_center()
            .when(show_sidebar, |el| el.bg(bt.element_active))
            .tooltip(|window, cx| Tooltip::text("Toggle pages sidebar", window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar_rail
                    .toggle(viewport_width_px, NARROW_SIDEBAR_BREAKPOINT_PX);
                cx.notify();
            }))
            .child(
                icons::icon(glyph::PanelLeft)
                    .size(px(14.0))
                    .text_color(if show_sidebar { bt.text } else { bt.text_muted }),
            );

        let compact_top_bar = viewport_width_px < COMPACT_TOP_BAR_BREAKPOINT_PX;

        let page_icon_el: AnyElement = if let Some(emoji) = self.active_meta.icon.clone() {
            div()
                .flex_none()
                .text_size(px(13.0))
                .child(emoji)
                .into_any_element()
        } else {
            icons::icon(glyph::FileText)
                .flex_none()
                .size(px(13.0))
                .text_color(bt.text_muted)
                .into_any_element()
        };

        let mode_toggle = bt.segmented(
            ("md-mode-seg", pane_seed),
            ["Page", "Source"],
            mode_idx,
            cx.listener(|this, ix: &usize, window, cx| {
                let next_mode = if *ix == 1 { Mode::Source } else { Mode::Blocks };
                this.set_editor_mode(next_mode, window, cx);
            }),
        );

        let pinned = self.active_meta.pinned;
        let star_icon = if pinned {
            icons::solid(glyph::Star)
                .size(px(14.0))
                .text_color(bt.warning)
        } else {
            icons::icon(glyph::Star)
                .size(px(14.0))
                .text_color(bt.text_muted)
        };
        let fav_btn = bt
            .ghost(("md-hdr-favorite", pane_seed))
            .size(px(26.0))
            .justify_center()
            .when(!has_active_note, |el| el.opacity(0.4))
            .tooltip(move |window, cx| {
                Tooltip::text(
                    if pinned {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    },
                    window,
                    cx,
                )
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_active_favorite(cx);
            }))
            .child(star_icon);

        let outline_btn = bt
            .ghost(("md-hdr-outline", pane_seed))
            .when(compact_top_bar, |el| el.size(px(26.0)).justify_center())
            .when(!compact_top_bar, |el| {
                el.h(px(26.0)).px(px(7.0)).gap(px(5.0))
            })
            .when(show_outline, |el| el.bg(bt.element_active))
            .when(!has_active_note, |el| el.opacity(0.4))
            .tooltip(|window, cx| Tooltip::text("Toggle page outline", window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.active_note_path.is_some() {
                    this.outline_rail
                        .toggle(viewport_width_px, NARROW_OUTLINE_BREAKPOINT_PX);
                    cx.notify();
                }
            }))
            .child(
                icons::icon(glyph::TableOfContents)
                    .size(px(13.5))
                    .text_color(if show_outline { bt.text } else { bt.text_muted }),
            )
            .when(!compact_top_bar, |el| {
                el.child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(if show_outline { bt.text } else { bt.text_muted })
                        .child("Outline"),
                )
            });

        let send_agent_btn = bt
            .ghost(("md-send-agent", pane_seed))
            .when(compact_top_bar, |el| el.size(px(26.0)).justify_center())
            .when(!compact_top_bar, |el| {
                el.h(px(26.0)).px(px(7.0)).gap(px(5.0))
            })
            .when(!has_active_note, |el| el.opacity(0.4))
            .tooltip(|window, cx| Tooltip::text("Send page to Coding Agent", window, cx))
            .on_click(cx.listener(|this, _, _, cx| {
                this.send_note_to_agent(cx);
            }))
            .child(
                icons::icon(glyph::Sparkles)
                    .size(px(13.0))
                    .text_color(bt.text_muted),
            )
            .when(!compact_top_bar, |el| {
                el.child(
                    div()
                        .text_style(TextStyle::Callout)
                        .text_color(bt.text_muted)
                        .child("Agent"),
                )
            });

        div()
            .flex_none()
            .h(px(TOP_BAR_HEIGHT_PX))
            .w_full()
            .px(px(10.0))
            .bg(bt.surface)
            .border_b_1()
            .border_color(bt.border_faint)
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
                    .gap(px(7.0))
                    .child(sidebar_btn)
                    .child(div().flex_none().w(px(1.0)).h(px(14.0)).bg(bt.border_faint))
                    .child(page_icon_el)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_style(TextStyle::Body)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(bt.text)
                            .child(page_title),
                    )
                    .children(save_indicator),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(has_active_note, |el| el.child(mode_toggle))
                    .child(fav_btn)
                    .child(outline_btn)
                    .child(send_agent_btn),
            )
            .into_any_element()
    }

    fn render_notice_strip(
        &self,
        bt: &BezelTheme,
        notice: &NoticeState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pane_seed = self.pane_seed();
        let can_retry_save =
            matches!(self.save_state, SaveState::Failed(_)) && self.active_note_path.is_some();

        bt.error_strip(notice.message.clone())
            .flex_none()
            .mx(px(12.0))
            .mt(px(8.0))
            .px(px(12.0))
            .py(px(7.0))
            .items_center()
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(can_retry_save, |el| {
                        el.child(
                            bt.ghost(("md-notice-retry", pane_seed))
                                .px(px(7.0))
                                .py(px(2.0))
                                .gap(px(4.0))
                                .text_style(TextStyle::Caption)
                                .text_color(bt.danger)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dirty = true;
                                    this.flush_active_note_save(cx);
                                }))
                                .child(
                                    icons::icon(glyph::RefreshCw)
                                        .size(px(11.0))
                                        .text_color(bt.danger),
                                )
                                .child("Retry save"),
                        )
                    })
                    .child(
                        bt.ghost(("md-notice-dismiss", pane_seed))
                            .size(px(20.0))
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_notice(cx)))
                            .child(
                                icons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(bt.danger_muted),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_seed = self.pane_seed();
        let now = current_unix_secs();
        let query = self.search_query.to_ascii_lowercase();
        let templates_open = self.inline_panel == Some(InlinePanel::Templates);

        let matching: Vec<&NoteFileInfo> = self
            .notes
            .iter()
            .filter(|note| {
                if query.is_empty() {
                    return true;
                }
                note.title.to_ascii_lowercase().contains(&query)
                    || note.snippet.to_ascii_lowercase().contains(&query)
                    || note.slug.to_ascii_lowercase().contains(&query)
            })
            .collect();

        let favorites: Vec<&NoteFileInfo> = matching.iter().copied().filter(|n| n.pinned).collect();
        let regular: Vec<&NoteFileInfo> = matching.iter().copied().filter(|n| !n.pinned).collect();

        let render_row = |note: &NoteFileInfo, section: &str, idx: usize, cx: &mut Context<Self>| {
            let is_active = self.active_note_path.as_ref() == Some(&note.path);
            let is_pending_delete = self.pending_delete_path.as_ref() == Some(&note.path);
            let path_open = note.path.clone();
            let path_ctx = note.path.clone();
            let path_pin = note.path.clone();
            let path_req_del = note.path.clone();
            let path_conf_del = note.path.clone();
            let rel_time = format_relative_timestamp(note.updated_unix_secs, now);
            let row_group: SharedString = format!("md-sb-{section}-{pane_seed}-{idx}").into();
            let pinned = note.pinned;

            let leading_icon: AnyElement = div()
                .flex_none()
                .w(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .child(if let Some(emoji) = note.icon.clone() {
                    div().text_size(px(12.5)).child(emoji).into_any_element()
                } else {
                    icons::icon(glyph::FileText)
                        .size(px(13.0))
                        .text_color(if is_active { bt.text } else { bt.text_faint })
                        .into_any_element()
                })
                .into_any_element();

            let pin_btn = div()
                .id(SharedString::from(format!(
                    "md-sb-pin-{section}-{pane_seed}-{idx}"
                )))
                .flex_none()
                .size(px(20.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(bt.element_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_note_pinned(path_pin.clone(), cx);
                }))
                .child(if pinned {
                    icons::solid(glyph::Star)
                        .size(px(11.0))
                        .text_color(bt.warning)
                } else {
                    icons::icon(glyph::Star)
                        .size(px(11.0))
                        .text_color(bt.text_faint)
                });

            let del_btn = div()
                .id(SharedString::from(format!(
                    "md-sb-del-{section}-{pane_seed}-{idx}"
                )))
                .flex_none()
                .size(px(20.0))
                .rounded(px(4.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(pinned, |el| {
                    el.opacity(0.0)
                        .group_hover(row_group.clone(), |s| s.opacity(1.0))
                })
                .hover(|s| s.bg(bt.danger.opacity(0.14)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.request_delete_note(path_req_del.clone(), cx);
                }))
                .child(
                    icons::icon(glyph::Trash)
                        .size(px(11.0))
                        .text_color(bt.text_faint),
                );

            let hover_actions_bg = bt.surface_raised;
            let row_actions: AnyElement = if pinned {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(pin_btn)
                    .child(del_btn)
                    .into_any_element()
            } else {
                div()
                    .absolute()
                    .right(px(6.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .pl(px(4.0))
                    .pr(px(2.0))
                    .rounded(px(BezelTheme::control_radius()))
                    .opacity(0.0)
                    .group_hover(row_group.clone(), move |s| {
                        s.opacity(1.0).bg(hover_actions_bg)
                    })
                    .child(pin_btn)
                    .child(del_btn)
                    .into_any_element()
            };

            let main_row = div()
                .id(SharedString::from(format!(
                    "md-sb-row-{section}-{pane_seed}-{idx}"
                )))
                .relative()
                .group(row_group)
                .w_full()
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(BezelTheme::control_radius()))
                .cursor_pointer()
                .when(is_active, |el| el.bg(bt.element_active))
                .when(!is_active, |el| el.hover(|s| s.bg(bt.element_hover)))
                .flex()
                .items_center()
                .gap(px(7.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_note(path_open.clone(), window, cx);
                }))
                .on_secondary_press(cx.listener(move |this, position, window, cx| {
                    cx.stop_propagation();
                    this.open_note_row_context_menu(path_ctx.clone(), *position, window, cx);
                }))
                .child(leading_icon)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_style(TextStyle::Callout)
                                .font_weight(if is_active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active { bt.text } else { bt.text_muted })
                                .child(note.title.clone()),
                        )
                        .when(!rel_time.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_style(TextStyle::Caption2)
                                    .text_color(bt.text_faint)
                                    .child(rel_time),
                            )
                        }),
                )
                .child(row_actions);

            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(main_row)
                .when(is_pending_delete, |el| {
                    let confirm_path = path_conf_del.clone();
                    el.child(
                        div()
                            .mx(px(4.0))
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.danger.opacity(0.10))
                            .border_1()
                            .border_color(bt.danger.opacity(0.28))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.danger_muted)
                                    .child("Delete page?"),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        bt.ghost(SharedString::from(format!(
                                            "md-sb-del-cancel-{section}-{pane_seed}-{idx}"
                                        )))
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text_muted)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.pending_delete_path = None;
                                            cx.notify();
                                        }))
                                        .child("Cancel"),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "md-sb-del-confirm-{section}-{pane_seed}-{idx}"
                                            )))
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(px(BezelTheme::control_radius()))
                                            .bg(bt.danger_strong)
                                            .text_style(TextStyle::Caption)
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(bt.on_accent)
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.9))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.confirm_delete_note(
                                                    confirm_path.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child("Delete"),
                                    ),
                            ),
                    )
                })
                .into_any_element()
        };

        let mut list_content = div()
            .id(("md-sidebar-list", pane_seed))
            .w_full()
            .flex_1()
            .min_h_0()
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if !favorites.is_empty() {
            list_content = list_content
                .child(
                    div()
                        .px(px(8.0))
                        .pt(px(4.0))
                        .pb(px(3.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_style(TextStyle::Caption2)
                                .text_color(bt.text_faint)
                                .child(popover::tracked_upper("Favorites")),
                        )
                        .child(
                            div()
                                .text_style(TextStyle::Caption2)
                                .text_color(bt.text_faint)
                                .child(format!("{}", favorites.len())),
                        ),
                )
                .children(
                    favorites
                        .iter()
                        .enumerate()
                        .map(|(idx, note)| render_row(note, "fav", idx, cx)),
                )
                .child(div().h(px(8.0)));
        }

        list_content = list_content.child(
            div()
                .px(px(8.0))
                .pt(px(4.0))
                .pb(px(3.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_style(TextStyle::Caption2)
                        .text_color(bt.text_faint)
                        .child(popover::tracked_upper("Pages")),
                )
                .child(
                    div()
                        .text_style(TextStyle::Caption2)
                        .text_color(bt.text_faint)
                        .child(format!("{}", regular.len())),
                ),
        );

        if matching.is_empty() {
            list_content = list_content.child(
                div()
                    .px(px(10.0))
                    .py(px(16.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_faint)
                            .child(if self.search_query.is_empty() {
                                "No pages yet"
                            } else {
                                "No matching pages"
                            }),
                    )
                    .when(!self.search_query.is_empty(), |el| {
                        el.child(
                            bt.ghost(("md-sb-clear-search-empty", pane_seed))
                                .px(px(8.0))
                                .py(px(3.0))
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx)))
                                .child("Clear search"),
                        )
                    }),
            );
        } else {
            list_content = list_content.children(
                regular
                    .iter()
                    .enumerate()
                    .map(|(idx, note)| render_row(note, "all", idx, cx)),
            );
        }

        let templates_panel = templates_open.then(|| {
            let templates = note_templates();
            div()
                .mx(px(8.0))
                .mb(px(6.0))
                .p(px(5.0))
                .rounded(px(BezelTheme::button_radius()))
                .bg(bt.surface_raised)
                .border_1()
                .border_color(bt.border)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(3.0))
                        .text_style(TextStyle::Caption2)
                        .text_color(bt.text_faint)
                        .child(popover::tracked_upper("Templates")),
                )
                .children(templates.into_iter().enumerate().map(
                    |(idx, (name, emoji, cover, body))| {
                        bt.ghost(SharedString::from(format!(
                            "md-tpl-{pane_seed}-{idx}"
                        )))
                        .w_full()
                        .px(px(6.0))
                        .py(px(4.5))
                        .gap(px(7.0))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.create_note_from_template(name, emoji, cover, body, window, cx);
                        }))
                        .child(div().flex_none().text_size(px(12.5)).child(emoji))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_style(TextStyle::Callout)
                                .text_color(bt.text)
                                .child(name),
                        )
                    },
                ))
        });

        let total_pages = self.notes.len();
        let count_label = if total_pages == 1 {
            "1 page".to_string()
        } else {
            format!("{total_pages} pages")
        };

        div()
            .flex_none()
            .w(px(clamp_sidebar_width(self.sidebar_width_px)))
            .h_full()
            .bg(bt.surface)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .px(px(10.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .child(
                        div()
                            .h(px(28.0))
                            .w_full()
                            .px(px(8.0))
                            .rounded(px(BezelTheme::control_radius()))
                            .bg(bt.input_bg)
                            .border_1()
                            .border_color(bt.border)
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                icons::icon(glyph::Search)
                                    .size(px(12.5))
                                    .text_color(bt.text_faint),
                            )
                            .child(div().flex_1().min_w_0().h_full().child(self.search_input.clone()))
                            .when(!self.search_query.is_empty(), |el| {
                                el.child(
                                    bt.ghost(("md-search-clear", pane_seed))
                                        .size(px(18.0))
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_search(cx);
                                        }))
                                        .child(
                                            icons::icon(glyph::X)
                                                .size(px(11.0))
                                                .text_color(bt.text_faint),
                                        ),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Button::new(("md-new-page", pane_seed), "New Page")
                                    .button_style(ButtonStyle::Secondary)
                                    .icon(glyph::Plus)
                                    .flex_1()
                                    .bg(bt.surface_raised)
                                    .border_color(bt.border)
                                    .on_press(cx.listener(|this, _: &(), window, cx| {
                                        this.create_new_note(window, cx);
                                    })),
                            )
                            .child(
                                bt.ghost(("md-templates-toggle", pane_seed))
                                    .size(px(BezelTheme::BUTTON_HEIGHT))
                                    .justify_center()
                                    .border_1()
                                    .border_color(if templates_open {
                                        bt.border_strong
                                    } else {
                                        bt.border
                                    })
                                    .when(templates_open, |el| el.bg(bt.element_active))
                                    .tooltip(|window, cx| Tooltip::text("Templates", window, cx))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_inline_panel(InlinePanel::Templates, window, cx);
                                    }))
                                    .child(
                                        icons::icon(glyph::LayoutTemplate)
                                            .size(px(13.5))
                                            .text_color(if templates_open {
                                                bt.text
                                            } else {
                                                bt.text_muted
                                            }),
                                    ),
                            ),
                    ),
            )
            .children(templates_panel)
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("md-sidebar-scroll-{pane_seed}")),
                    list_content,
                    Axis::Vertical,
                )
                .fill(),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(28.0))
                    .px(px(12.0))
                    .border_t_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_faint)
                    .child(count_label)
                    .child("⌘S save"),
            )
            .into_any_element()
    }

    fn render_icon_picker_popover(
        &self,
        target: PagePickerPopup,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.picker_popup.get().copied() != Some(target) {
            return None;
        }
        let pane_seed = self.pane_seed();
        let has_icon = self.active_meta.icon.is_some();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .occlude()
                .w(px(236.0))
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_style(TextStyle::Caption2)
                                .text_color(bt.text_faint)
                                .child(popover::tracked_upper("Page Icon")),
                        )
                        .when(has_icon, |el| {
                            el.child(
                                bt.ghost(("md-icon-remove", pane_seed))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_page_icon(None, cx);
                                    }))
                                    .child("Remove"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .children(PAGE_ICONS.iter().enumerate().map(|(idx, &emoji)| {
                            let chosen = emoji.to_string();
                            let active = self.active_meta.icon.as_deref() == Some(emoji);
                            bt.ghost(SharedString::from(format!("md-icon-opt-{pane_seed}-{idx}")))
                                .size(px(32.0))
                                .justify_center()
                                .when(active, |el| el.bg(bt.element_active))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_page_icon(Some(chosen.clone()), cx);
                                }))
                                .child(div().text_size(px(18.0)).child(emoji))
                        })),
                ),
            |v| &mut v.picker_popup,
            cx,
        );

        Some(popover::anchored_menu_below(
            SharedString::from(format!("md-icon-popover-{pane_seed}")),
            card.into_any_element(),
            self.picker_popup.closing_since(),
        ))
    }

    fn render_cover_picker_popover(
        &self,
        target: PagePickerPopup,
        bt: &BezelTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.picker_popup.get().copied() != Some(target) {
            return None;
        }
        let pane_seed = self.pane_seed();
        let active_preset = self.active_meta.cover.as_deref().map(CoverPreset::from_key);
        let has_cover = active_preset.is_some();

        let card = popover::dismiss_on_out(
            popover::popover_card(bt)
                .occlude()
                .w(px(252.0))
                .p(px(8.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px(px(2.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_style(TextStyle::Caption2)
                                .text_color(bt.text_faint)
                                .child(popover::tracked_upper("Cover")),
                        )
                        .when(has_cover, |el| {
                            el.child(
                                bt.ghost(("md-cover-popover-remove", pane_seed))
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .text_style(TextStyle::Caption)
                                    .text_color(bt.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.set_page_cover(None, cx);
                                    }))
                                    .child("Remove"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .children(CoverPreset::ALL.into_iter().enumerate().map(|(idx, p)| {
                            let active = active_preset == Some(p);
                            let key = p.key().to_string();
                            let raised_hover_bg = bt.surface_raised_hover;
                            div()
                                .id(SharedString::from(format!(
                                    "md-cover-preset-{pane_seed}-{idx}"
                                )))
                                .px(px(8.0))
                                .py(px(4.5))
                                .rounded(px(BezelTheme::control_radius()))
                                .border_1()
                                .border_color(if active {
                                    bt.border_strong
                                } else {
                                    bt.border_faint
                                })
                                .bg(if active {
                                    bt.element_active
                                } else {
                                    bt.surface_raised
                                })
                                .cursor_pointer()
                                .when(!active, |el| el.hover(move |s| s.bg(raised_hover_bg)))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_page_cover(Some(key.clone()), cx);
                                }))
                                .child(
                                    div()
                                        .size(px(10.0))
                                        .rounded_full()
                                        .bg(p.swatch_color()),
                                )
                                .child(
                                    div()
                                        .text_style(TextStyle::Caption)
                                        .text_color(bt.text)
                                        .child(p.label()),
                                )
                        })),
                ),
            |v| &mut v.picker_popup,
            cx,
        );

        let id = SharedString::from(format!("md-cover-popover-{pane_seed}"));
        let closing = self.picker_popup.closing_since();
        Some(if target == PagePickerPopup::CoverFromBanner {
            popover::anchored_menu_below_end(id, card.into_any_element(), closing)
        } else {
            popover::anchored_menu_below(id, card.into_any_element(), closing)
        })
    }

    fn render_cover_banner(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let cover_key = self.active_meta.cover.as_deref()?;
        let pane_seed = self.pane_seed();
        let preset = CoverPreset::from_key(cover_key);
        let (start_c, end_c) = preset.gradient_colors(bt.appearance);
        let cover_picker_mounted =
            self.picker_popup.get().copied() == Some(PagePickerPopup::CoverFromBanner);
        let banner_group: SharedString = format!("md-cover-grp-{pane_seed}").into();

        let change_cover_trigger = popover::trigger_press_matching(
            div()
                .id(("md-cover-change", pane_seed))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(BezelTheme::control_radius()))
                .bg(bt.surface_overlay.opacity(0.9))
                .border_1()
                .border_color(bt.border)
                .text_style(TextStyle::Caption)
                .text_color(bt.text)
                .cursor_pointer()
                .hover(|s| s.bg(bt.surface_overlay))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.toggle_picker_popup(PagePickerPopup::CoverFromBanner, window, cx);
                }))
                .child("Change cover"),
            |v| &mut v.picker_popup,
            |open| *open == PagePickerPopup::CoverFromBanner,
            cx,
        );

        let cover_picker_menu =
            self.render_cover_picker_popover(PagePickerPopup::CoverFromBanner, bt, cx);

        Some(
            div()
                .id(("md-cover-banner", pane_seed))
                .group(banner_group.clone())
                .relative()
                .w_full()
                .h(px(COVER_HEIGHT_PX))
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(start_c, 0.0),
                    linear_color_stop(end_c, 1.0),
                ))
                .border_b_1()
                .border_color(bt.border_faint)
                .child(
                    div()
                        .absolute()
                        .right(px(16.0))
                        .bottom(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .when(cover_picker_mounted, |el| el.opacity(1.0))
                        .when(!cover_picker_mounted, |el| {
                            el.opacity(0.0)
                                .group_hover(banner_group, |s| s.opacity(1.0))
                        })
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .child(change_cover_trigger)
                                .children(cover_picker_menu),
                        )
                        .child(
                            div()
                                .id(("md-cover-remove", pane_seed))
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(BezelTheme::control_radius()))
                                .bg(bt.surface_overlay.opacity(0.9))
                                .border_1()
                                .border_color(bt.border)
                                .text_style(TextStyle::Caption)
                                .text_color(bt.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.bg(bt.surface_overlay).text_color(bt.text))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.set_page_cover(None, cx);
                                }))
                                .child("Remove"),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_editorial_canvas(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_seed = self.pane_seed();
        let has_cover = self.active_meta.cover.is_some();
        let has_icon = self.active_meta.icon.is_some();
        let adding_tag = self.inline_panel == Some(InlinePanel::AddTag);
        let strip_pinned_visible = matches!(
            self.picker_popup.get().copied(),
            Some(PagePickerPopup::IconFromStrip | PagePickerPopup::CoverFromStrip)
        );
        let text_inset = cx.editor_layout().text_inset;
        let now = current_unix_secs();

        let updated_secs = self
            .active_note_path
            .as_ref()
            .and_then(|path| self.notes.iter().find(|n| &n.path == path))
            .map(|n| n.updated_unix_secs)
            .unwrap_or(0);
        let rel = format_relative_timestamp(updated_secs, now);
        let meta_summary = {
            let mut parts = Vec::new();
            if !rel.is_empty() {
                parts.push(format!("Updated {rel}"));
            }
            parts.push(if self.stats.words == 1 {
                "1 word".to_string()
            } else {
                format!("{} words", self.stats.words)
            });
            if self.stats.reading_minutes > 0 {
                parts.push(format!("{} min read", self.stats.reading_minutes));
            }
            parts.join(" · ")
        };

        let show_hover_strip =
            !has_icon || !has_cover || (self.active_meta.tags.is_empty() && !adding_tag);
        let header_group: SharedString = format!("md-page-hdr-{pane_seed}").into();

        let add_icon_menu =
            (!has_icon).then(|| self.render_icon_picker_popover(PagePickerPopup::IconFromStrip, bt, cx)).flatten();
        let add_cover_menu =
            (!has_cover).then(|| self.render_cover_picker_popover(PagePickerPopup::CoverFromStrip, bt, cx)).flatten();

        let hover_strip = show_hover_strip.then(|| {
            let add_icon_trigger = (!has_icon).then(|| {
                let btn = popover::trigger_press_matching(
                    bt.ghost(("md-add-icon", pane_seed))
                        .px(px(7.0))
                        .py(px(3.0))
                        .gap(px(5.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.toggle_picker_popup(PagePickerPopup::IconFromStrip, window, cx);
                        }))
                        .child(
                            icons::icon(glyph::FaceSlightlySmiling)
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                        )
                        .child("Add icon"),
                    |v| &mut v.picker_popup,
                    |open| *open == PagePickerPopup::IconFromStrip,
                    cx,
                );
                div()
                    .relative()
                    .flex_none()
                    .child(btn)
                    .children(add_icon_menu)
            });

            let add_cover_trigger = (!has_cover).then(|| {
                let btn = popover::trigger_press_matching(
                    bt.ghost(("md-add-cover", pane_seed))
                        .px(px(7.0))
                        .py(px(3.0))
                        .gap(px(5.0))
                        .text_style(TextStyle::Caption)
                        .text_color(bt.text_muted)
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.toggle_picker_popup(PagePickerPopup::CoverFromStrip, window, cx);
                        }))
                        .child(
                            icons::icon(glyph::Image)
                                .size(px(12.0))
                                .text_color(bt.text_muted),
                        )
                        .child("Add cover"),
                    |v| &mut v.picker_popup,
                    |open| *open == PagePickerPopup::CoverFromStrip,
                    cx,
                );
                div()
                    .relative()
                    .flex_none()
                    .child(btn)
                    .children(add_cover_menu)
            });

            div()
                .mb(px(6.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .when(strip_pinned_visible, |el| el.opacity(1.0))
                .when(!strip_pinned_visible, |el| {
                    el.opacity(0.0)
                        .group_hover(header_group.clone(), |s| s.opacity(1.0))
                })
                .children(add_icon_trigger)
                .children(add_cover_trigger)
                .when(self.active_meta.tags.is_empty() && !adding_tag, |el| {
                    el.child(
                        bt.ghost(("md-add-tag-hdr", pane_seed))
                            .px(px(7.0))
                            .py(px(3.0))
                            .gap(px(5.0))
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_muted)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_adding_tag(window, cx);
                            }))
                            .child(
                                icons::icon(glyph::Tag)
                                    .size(px(12.0))
                                    .text_color(bt.text_muted),
                            )
                            .child("Add tag"),
                    )
                })
        });

        let badge_icon_menu = has_icon
            .then(|| self.render_icon_picker_popover(PagePickerPopup::IconFromBadge, bt, cx))
            .flatten();

        let icon_button = self.active_meta.icon.clone().map(|emoji| {
            let trigger = popover::trigger_press_matching(
                bt.ghost(("md-page-icon-btn", pane_seed))
                    .size(px(40.0))
                    .justify_center()
                    .rounded(px(BezelTheme::button_radius()))
                    .tooltip(|window, cx| Tooltip::text("Change page icon", window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.toggle_picker_popup(PagePickerPopup::IconFromBadge, window, cx);
                    }))
                    .child(div().text_size(px(32.0)).line_height(px(36.0)).child(emoji)),
                |v| &mut v.picker_popup,
                |open| *open == PagePickerPopup::IconFromBadge,
                cx,
            );
            div()
                .relative()
                .flex_none()
                .self_start()
                .mb(px(6.0))
                .child(trigger)
                .children(badge_icon_menu)
        });

        let tag_pills = self.active_meta.tags.iter().enumerate().map(|(idx, tag)| {
            bt.tag(tag.clone())
                .id(SharedString::from(format!("md-tag-{pane_seed}-{idx}")))
                .cursor_pointer()
                .hover(|s| s.bg(bt.element_hover))
                .tooltip(|window, cx| Tooltip::text("Remove tag", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.remove_tag(idx, cx);
                }))
        });

        let add_tag_control: AnyElement = if adding_tag {
            div()
                .w(px(116.0))
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(BezelTheme::control_radius()))
                .bg(bt.input_bg)
                .border_1()
                .border_color(bt.border_strong)
                .flex()
                .items_center()
                .child(self.tag_input.clone())
                .into_any_element()
        } else {
            bt.ghost(("md-add-tag-btn", pane_seed))
                .px(px(6.0))
                .py(px(2.0))
                .gap(px(3.0))
                .text_style(TextStyle::Caption)
                .text_color(bt.text_faint)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.start_adding_tag(window, cx);
                }))
                .child(
                    icons::icon(glyph::Plus)
                        .size(px(10.5))
                        .text_color(bt.text_faint),
                )
                .child("Tag")
                .into_any_element()
        };

        let page_header = div()
            .id(("md-page-header-wrap", pane_seed))
            .group(header_group)
            .w_full()
            .pl(px(text_inset))
            .flex()
            .flex_col()
            .children(hover_strip)
            .children(icon_button)
            .child(
                div()
                    .w_full()
                    .min_h(px(40.0))
                    .py(px(6.0))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .font_weight(FontWeight::BOLD)
                    .child(
                        div()
                            .w_full()
                            .flex_1()
                            .min_h(px(44.0))
                            .child(self.title_input.clone()),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .mt(px(10.0))
                    .mb(px(20.0))
                    .pb(px(14.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_style(TextStyle::Caption)
                            .text_color(bt.text_muted)
                            .child(meta_summary),
                    )
                    .children(tag_pills)
                    .child(add_tag_control),
            );

        let editorial_column = div()
            .w_full()
            .when(!cx.global::<AppThemeState>().settings.notes_wide, |el| {
                el.max_w(px(EDITORIAL_MAX_WIDTH_PX))
            })
            .mx_auto()
            .px(px(28.0))
            .pt(px(if has_cover { 20.0 } else { 32.0 }))
            .pb(px(88.0))
            .flex()
            .flex_col()
            .child(page_header)
            .child(div().w_full().min_h(px(320.0)).child(self.editor.clone()))
            .child(
                div()
                    .id(("md-canvas-tail", pane_seed))
                    .w_full()
                    .h(px(140.0))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.focus_editor_end(window, cx);
                        }),
                    ),
            );

        let scroll_content = div()
            .id(("md-page-scroll-body", pane_seed))
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(self.render_cover_banner(bt, cx))
            .child(editorial_column);

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(bt.bg)
            .flex()
            .flex_col()
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("md-page-scroll-{pane_seed}")),
                    scroll_content,
                    Axis::Vertical,
                )
                .fill()
                .track_scroll(&self.page_scroll_handle),
            )
            .into_any_element()
    }

    fn render_outline_rail(&self, bt: &BezelTheme, cx: &mut Context<Self>) -> AnyElement {
        let pane_seed = self.pane_seed();

        let mut list = div()
            .id(("md-outline-list", pane_seed))
            .w_full()
            .flex_1()
            .min_h_0()
            .px(px(8.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0));

        if self.outline.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(10.0))
                    .text_style(TextStyle::Caption)
                    .text_color(bt.text_faint)
                    .child("Add H1–H3 headings to populate the outline."),
            );
        } else {
            list = list.children(self.outline.iter().enumerate().map(|(idx, heading)| {
                let indent_px = match heading.level {
                    1 => 0.0,
                    2 => 10.0,
                    _ => 20.0,
                };
                let weight = if heading.level == 1 {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                };
                bt.ghost(SharedString::from(format!("md-toc-{pane_seed}-{idx}")))
                    .w_full()
                    .pl(px(8.0 + indent_px))
                    .pr(px(8.0))
                    .py(px(4.5))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.jump_to_outline_heading(idx, window, cx);
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_style(TextStyle::Callout)
                            .font_weight(weight)
                            .text_color(if heading.level == 1 {
                                bt.text
                            } else {
                                bt.text_muted
                            })
                            .child(heading.title.clone()),
                    )
            }));
        }

        div()
            .flex_none()
            .w(px(clamp_outline_width(self.outline_width_px)))
            .h_full()
            .bg(bt.surface)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(34.0))
                    .px(px(12.0))
                    .border_b_1()
                    .border_color(bt.border_faint)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_style(TextStyle::Caption2)
                            .text_color(bt.text_faint)
                            .child(popover::tracked_upper("On this page")),
                    )
                    .child(
                        bt.ghost(("md-outline-close", pane_seed))
                            .size(px(20.0))
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.outline_rail.close();
                                cx.notify();
                            }))
                            .child(
                                icons::icon(glyph::X)
                                    .size(px(12.0))
                                    .text_color(bt.text_faint),
                            ),
                    ),
            )
            .child(
                scroll::Viewport::new(
                    SharedString::from(format!("md-outline-scroll-{pane_seed}")),
                    list,
                    Axis::Vertical,
                )
                .fill(),
            )
            .into_any_element()
    }
}

impl Render for MarkdownEditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() && self.dragging_split.is_some() {
            self.dragging_split = None;
        }
        if let Some(expected_gen) = self.pending_focus_title_gen.take()
            && self.open_generation == expected_gen
        {
            let title_input = self.title_input.clone();
            window.defer(cx, move |window, cx| {
                title_input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all_text(cx);
                });
            });
        }

        let bt = BezelTheme::of(cx).clone();
        let pane_seed = self.pane_seed();
        let has_active_note = self.active_note_path.is_some();
        let measured_width = self.pane_width_px.get();
        let pane_width_px = if measured_width > 1.0 {
            measured_width
        } else {
            f32::from(window.viewport_size().width)
        };

        let show_sidebar = self
            .sidebar_rail
            .resolve(pane_width_px, NARROW_SIDEBAR_BREAKPOINT_PX);
        let outline_visible = self
            .outline_rail
            .resolve(pane_width_px, NARROW_OUTLINE_BREAKPOINT_PX);
        let show_outline = has_active_note && outline_visible;

        let top_bar = self.render_top_bar(
            &bt,
            show_sidebar,
            show_outline,
            has_active_note,
            pane_width_px,
            cx,
        );
        let notice_strip = self
            .status_notice
            .as_ref()
            .map(|notice| self.render_notice_strip(&bt, notice, cx));
        let sidebar = show_sidebar.then(|| self.render_sidebar(&bt, cx));
        let outline = show_outline.then(|| self.render_outline_rail(&bt, cx));

        let sidebar_handle = show_sidebar.then(|| {
            let drag_view = cx.entity().clone();
            bt.split_handle(
                Axis::Horizontal,
                SplitStyle::Line {
                    dragging: self.dragging_split == Some(NotesSplitEdge::Sidebar),
                },
            )
            .id(("md-sidebar-split-handle", pane_seed))
            .on_drag(
                NotesSplitDrag {
                    pane_seed,
                    edge: NotesSplitEdge::Sidebar,
                },
                move |_, _, _, cx| {
                    drag_view.update(cx, |this, cx| {
                        this.dragging_split = Some(NotesSplitEdge::Sidebar);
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
                    this.sidebar_width_px = DEFAULT_SIDEBAR_WIDTH_PX;
                    this.dragging_split = None;
                    cx.notify();
                }
            }))
        });

        let outline_handle = show_outline.then(|| {
            let drag_view = cx.entity().clone();
            bt.split_handle(
                Axis::Horizontal,
                SplitStyle::Line {
                    dragging: self.dragging_split == Some(NotesSplitEdge::Outline),
                },
            )
            .id(("md-outline-split-handle", pane_seed))
            .on_drag(
                NotesSplitDrag {
                    pane_seed,
                    edge: NotesSplitEdge::Outline,
                },
                move |_, _, _, cx| {
                    drag_view.update(cx, |this, cx| {
                        this.dragging_split = Some(NotesSplitEdge::Outline);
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
                    this.outline_width_px = DEFAULT_OUTLINE_WIDTH_PX;
                    this.dragging_split = None;
                    cx.notify();
                }
            }))
        });

        let row_context_menu = self.row_context_menu.render(
            format!("md-row-ctx-{pane_seed}"),
            |v| &mut v.row_context_menu,
            window,
            cx,
        );

        let main_surface: AnyElement = if self.loading_initial {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .bg(bt.bg)
                .flex()
                .items_center()
                .justify_center()
                .text_style(TextStyle::Body)
                .text_color(bt.text_muted)
                .child("Loading pages…")
                .into_any_element()
        } else if !has_active_note {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .bg(bt.bg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .child(bt.empty_state(
                    glyph::BookOpen,
                    "No page selected",
                    "Create a Notion-style page for specs, diagrams, checklists, or agent prompts.",
                ))
                .child(
                    Button::new(("md-empty-new-note", pane_seed), "New Page")
                        .button_style(ButtonStyle::Prominent)
                        .icon(glyph::Plus)
                        .on_press(cx.listener(|this, _: &(), window, cx| {
                            this.create_new_note(window, cx);
                        })),
                )
                .into_any_element()
        } else {
            self.render_editorial_canvas(&bt, cx)
        };

        let pane_width_cell = Rc::clone(&self.pane_width_px);
        let weak_self = cx.entity().downgrade();
        let width_observer = canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                let width = f32::from(bounds.size.width);
                if width > 1.0 {
                    let prev = pane_width_cell.replace(width);
                    let crossed = prev <= 1.0
                        || (prev < NARROW_SIDEBAR_BREAKPOINT_PX)
                            != (width < NARROW_SIDEBAR_BREAKPOINT_PX)
                        || (prev < NARROW_OUTLINE_BREAKPOINT_PX)
                            != (width < NARROW_OUTLINE_BREAKPOINT_PX)
                        || (prev < COMPACT_TOP_BAR_BREAKPOINT_PX)
                            != (width < COMPACT_TOP_BAR_BREAKPOINT_PX);
                    if crossed {
                        let weak = weak_self.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |_, cx| {
                                cx.notify();
                            });
                        });
                    }
                }
            },
        )
        .w_full()
        .h(px(0.0))
        .flex_none();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(bt.bg)
            .text_color(bt.text)
            .font_family(bt.font_sans.clone())
            .track_focus(&self.focus_handle)
            .child(width_observer)
            .capture_action::<bezel_editor::keys::Dismiss>(cx.listener(
                |this, _, window, cx| {
                    if this.has_transient_popover() {
                        this.dismiss_transient_popovers(window, cx);
                        cx.stop_propagation();
                    } else if !this.editor.read(cx).selection().is_collapsed() {
                        // Let `Editor::dismiss` collapse the selection while keeping editor focus.
                    } else {
                        // Let `Editor::dismiss` run (closing any open slash/mention/dropdown menu),
                        // then defer moving focus outward onto `this.focus_handle` so a subsequent
                        // `Esc` propagates to `WorkspaceView` and exits Tier 1 Notes per ADR-005.
                        let fh = this.focus_handle.clone();
                        window.defer(cx, move |window, cx| window.focus(&fh, cx));
                    }
                },
            ))
            .capture_key_down(cx.listener(Self::handle_capture_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if window.default_prevented() {
                        return;
                    }
                    let child_focused = this.editor.read(cx).focus_handle(cx).is_focused(window)
                        || this.title_input.read(cx).focus_handle(cx).is_focused(window)
                        || this.tag_input.read(cx).focus_handle(cx).is_focused(window)
                        || this.search_input.read(cx).focus_handle(cx).is_focused(window);
                    if !child_focused {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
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
            .child(top_bar)
            .children(notice_strip)
            .child(
                div()
                    .id(("md-workspace-split", pane_seed))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<NotesSplitDrag>, _, cx| {
                            let drag = event.drag(cx);
                            if drag.pane_seed != pane_seed {
                                return;
                            }
                            let zoom = crate::theme::app_zoom().max(0.1);
                            match drag.edge {
                                NotesSplitEdge::Sidebar => {
                                    let rel_x = (f32::from(event.event.position.x)
                                        - f32::from(event.bounds.origin.x))
                                        / zoom;
                                    this.sidebar_width_px = clamp_sidebar_width(rel_x);
                                }
                                NotesSplitEdge::Outline => {
                                    let right_x = f32::from(event.bounds.origin.x)
                                        + f32::from(event.bounds.size.width);
                                    let from_right =
                                        (right_x - f32::from(event.event.position.x)) / zoom;
                                    this.outline_width_px = clamp_outline_width(from_right);
                                }
                            }
                            cx.notify();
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
                    .children(sidebar)
                    .children(sidebar_handle)
                    .child(main_surface)
                    .children(outline_handle)
                    .children(outline),
            )
            .children(row_context_menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_queue_coalesces_saves_for_same_path_preserving_fifo_order() {
        let mut queue = VecDeque::new();
        let a = PathBuf::from("/notes/a.md");
        let b = PathBuf::from("/notes/b.md");
        let meta = PageMeta::default();

        enqueue_save_op(
            &mut queue,
            a.clone(),
            meta.clone(),
            "A1".into(),
            "body 1".into(),
        );
        enqueue_save_op(
            &mut queue,
            b.clone(),
            meta.clone(),
            "B1".into(),
            "body B".into(),
        );
        enqueue_save_op(
            &mut queue,
            a.clone(),
            meta.clone(),
            "A2".into(),
            "body 2".into(),
        );

        assert_eq!(queue.len(), 2);
        assert_eq!(
            queue[0],
            NoteIoOp::Save {
                path: a,
                meta: meta.clone(),
                title: "A2".into(),
                body: "body 2".into(),
            }
        );
        assert_eq!(
            queue[1],
            NoteIoOp::Save {
                path: b,
                meta,
                title: "B1".into(),
                body: "body B".into(),
            }
        );
    }

    #[test]
    fn io_queue_delete_drops_queued_writes_for_target_only() {
        let mut queue = VecDeque::new();
        let a = PathBuf::from("/notes/a.md");
        let b = PathBuf::from("/notes/b.md");
        let meta = PageMeta::default();

        enqueue_save_op(
            &mut queue,
            a.clone(),
            meta.clone(),
            "A1".into(),
            "body A".into(),
        );
        enqueue_save_op(
            &mut queue,
            b.clone(),
            meta.clone(),
            "B1".into(),
            "body B".into(),
        );
        enqueue_rename_op(
            &mut queue,
            a.clone(),
            meta.clone(),
            "A renamed".into(),
            "body A2".into(),
        );
        enqueue_set_pinned_op(&mut queue, a.clone(), true);
        enqueue_delete_op(&mut queue, a.clone());
        enqueue_delete_op(&mut queue, a.clone());

        assert_eq!(queue.len(), 2);
        assert_eq!(
            queue[0],
            NoteIoOp::Save {
                path: b,
                meta,
                title: "B1".into(),
                body: "body B".into(),
            }
        );
        assert_eq!(queue[1], NoteIoOp::Delete { path: a });
    }

    #[test]
    fn io_queue_remaps_edits_and_deletes_after_in_flight_rename() {
        let mut queue = VecDeque::new();
        let old_path = PathBuf::from("/notes/draft.md");
        let new_path = PathBuf::from("/notes/final-spec.md");
        let other = PathBuf::from("/notes/other.md");
        let meta = PageMeta::default();

        enqueue_save_op(
            &mut queue,
            old_path.clone(),
            meta.clone(),
            "Final Spec".into(),
            "Edited during rename".into(),
        );
        enqueue_save_op(
            &mut queue,
            other.clone(),
            meta.clone(),
            "Other".into(),
            "Other body".into(),
        );

        remap_queued_path(&mut queue, &old_path, &new_path);

        assert_eq!(
            queue[0],
            NoteIoOp::Save {
                path: new_path.clone(),
                meta: meta.clone(),
                title: "Final Spec".into(),
                body: "Edited during rename".into(),
            }
        );
        assert_eq!(
            queue[1],
            NoteIoOp::Save {
                path: other,
                meta,
                title: "Other".into(),
                body: "Other body".into(),
            }
        );
        assert!(has_queued_write_for(&queue, &new_path));
        assert!(!has_queued_write_for(&queue, &old_path));

        let mut del_queue = VecDeque::new();
        enqueue_delete_op(&mut del_queue, old_path.clone());
        remap_queued_path(&mut del_queue, &old_path, &new_path);
        assert_eq!(del_queue[0], NoteIoOp::Delete { path: new_path });
    }

    #[test]
    fn latest_pending_snapshot_and_open_result_guard_prevent_stale_overwrites() {
        let a = PathBuf::from("/notes/a.md");
        let meta = PageMeta {
            icon: Some("🚀".into()),
            ..PageMeta::default()
        };
        let in_flight = NoteIoOp::Save {
            path: a.clone(),
            meta: meta.clone(),
            title: "T1".into(),
            body: "B1".into(),
        };
        let mut queue = VecDeque::new();
        assert_eq!(
            latest_pending_snapshot(Some(&in_flight), &queue, &a),
            Some((meta.clone(), "T1".into(), "B1".into()))
        );

        enqueue_set_pinned_op(&mut queue, a.clone(), true);
        let mut pinned_meta = meta.clone();
        pinned_meta.pinned = true;
        assert_eq!(
            latest_pending_snapshot(Some(&in_flight), &queue, &a),
            Some((pinned_meta, "T1".into(), "B1".into()))
        );

        enqueue_save_op(
            &mut queue,
            a.clone(),
            meta.clone(),
            "T2".into(),
            "B2".into(),
        );
        assert_eq!(
            latest_pending_snapshot(Some(&in_flight), &queue, &a),
            Some((meta, "T2".into(), "B2".into()))
        );

        enqueue_delete_op(&mut queue, a.clone());
        assert_eq!(latest_pending_snapshot(Some(&in_flight), &queue, &a), None);

        assert!(should_apply_open_result(3, 3, false, true));
        assert!(!should_apply_open_result(4, 3, false, true));
        assert!(!should_apply_open_result(3, 3, true, true));
        assert!(!should_apply_open_result(3, 3, false, false));
    }

    #[test]
    fn pending_pinned_override_respects_fifo_in_flight_queue_and_delete() {
        let a = PathBuf::from("/notes/a.md");
        let b = PathBuf::from("/notes/b.md");
        let mut queue = VecDeque::new();

        // Nothing pending -> None
        assert_eq!(pending_pinned_override(None, &queue, &a), None);

        // In-flight SetPinned applies to target only
        let in_flight_pin = NoteIoOp::SetPinned {
            path: a.clone(),
            pinned: true,
        };
        assert_eq!(
            pending_pinned_override(Some(&in_flight_pin), &queue, &a),
            Some(true)
        );
        assert_eq!(
            pending_pinned_override(Some(&in_flight_pin), &queue, &b),
            None
        );

        // Later queued SetPinned overrides in-flight SetPinned
        enqueue_set_pinned_op(&mut queue, a.clone(), false);
        assert_eq!(
            pending_pinned_override(Some(&in_flight_pin), &queue, &a),
            Some(false)
        );

        // Later queued Save with pinned=true overrides earlier SetPinned
        let pinned_meta = PageMeta {
            pinned: true,
            ..PageMeta::default()
        };
        enqueue_save_op(
            &mut queue,
            a.clone(),
            pinned_meta,
            "Title".into(),
            "Body".into(),
        );
        assert_eq!(
            pending_pinned_override(Some(&in_flight_pin), &queue, &a),
            Some(true)
        );

        // Queued Delete cancels any pending pin override for target
        enqueue_delete_op(&mut queue, a.clone());
        assert_eq!(
            pending_pinned_override(Some(&in_flight_pin), &queue, &a),
            None
        );
    }

    #[test]
    fn outline_extraction_parses_headings_and_skips_code_fences() {
        let src = "# Overview\n\nSome prose\n\n```rust\n# Not a heading\n## Also code\n```\n\n## Architecture\n\n### Persistence\n";
        let from_src = extract_outline_headings_from_source(src);
        assert_eq!(from_src.len(), 3);
        assert_eq!(from_src[0].level, 1);
        assert_eq!(from_src[0].title, "Overview");
        assert_eq!(from_src[0].target, OutlineTarget::SourceOffset(0));
        assert_eq!(from_src[1].level, 2);
        assert_eq!(from_src[1].title, "Architecture");
        assert_eq!(from_src[2].level, 3);
        assert_eq!(from_src[2].title, "Persistence");

        let parsed = bezel_markdown::parse(src);
        let from_doc = extract_outline_headings_from_doc(&parsed);
        assert_eq!(from_doc.len(), 3);
        assert_eq!(from_doc[0].title, "Overview");
        assert_eq!(from_doc[1].title, "Architecture");
        assert_eq!(from_doc[2].title, "Persistence");
    }

    #[test]
    fn custom_slash_items_include_visual_blocks() {
        let items = build_notion_slash_items();
        let row_labels: Vec<&str> = items
            .iter()
            .filter_map(|item| match item {
                SlashItem::Row(row) => Some(row.label.as_ref()),
                _ => None,
            })
            .collect();
        assert!(row_labels.contains(&"Mermaid diagram"));
        assert!(row_labels.contains(&"Bar chart"));
        assert!(row_labels.contains(&"Vega-Lite chart"));
    }

    #[test]
    fn flush_note_io_queue_sync_executes_save_rename_pin_and_delete_in_order() {
        let tmp = std::env::temp_dir().join(format!(
            "term-emu-md-flush-sync-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("create temp root");

        let meta = PageMeta {
            icon: Some("📝".into()),
            cover: None,
            pinned: false,
            tags: vec!["draft".into()],
        };
        let (note_a, _) = create_note_with_meta(&tmp, &meta, "First Note", "initial body")
            .expect("create note A");
        let (note_b, _) = create_note_with_meta(&tmp, &meta, "Temp Note", "to be deleted")
            .expect("create note B");

        let mut queue = VecDeque::new();
        enqueue_save_op(
            &mut queue,
            note_a.path.clone(),
            meta.clone(),
            "First Note".into(),
            "updated body".into(),
        );
        enqueue_rename_op(
            &mut queue,
            note_a.path.clone(),
            meta.clone(),
            "Renamed Note".into(),
            "final body".into(),
        );
        // Queued SetPinned targeting the pre-rename path must be remapped to the renamed path.
        queue.push_back(NoteIoOp::SetPinned {
            path: note_a.path.clone(),
            pinned: true,
        });
        // Queued Duplicate targeting the pre-rename path must be remapped and read post-rename content.
        enqueue_duplicate_op(&mut queue, note_a.path.clone(), None, Vec::new(), 1);
        enqueue_delete_op(&mut queue, note_b.path.clone());

        let outcome = flush_note_io_queue_sync(&tmp, &mut queue);
        assert!(
            outcome.errors.is_empty(),
            "unexpected flush errors: {:?}",
            outcome.errors
        );
        assert!(queue.is_empty());
        assert_eq!(outcome.renames.len(), 1);
        assert_eq!(outcome.created.len(), 1);

        let renamed_path = &outcome.renames[0].1;
        assert!(renamed_path.exists());
        assert!(!note_b.path.exists());

        let (loaded_meta, loaded_title, loaded_body) =
            load_note_with_meta(renamed_path).expect("load renamed note");
        assert_eq!(loaded_title, "Renamed Note");
        assert_eq!(loaded_body.trim(), "final body");
        assert!(loaded_meta.pinned);

        let dup_info = &outcome.created[0];
        assert!(dup_info.path.exists());
        assert_ne!(&dup_info.path, renamed_path);
        let (dup_meta, dup_title, dup_body) =
            load_note_with_meta(&dup_info.path).expect("load duplicated note");
        assert_eq!(dup_title, "Renamed Note (Copy)");
        assert_eq!(dup_body.trim(), "final body");
        assert!(!dup_meta.pinned);
        assert_eq!(dup_meta.icon, meta.icon);
        assert_eq!(dup_meta.tags, meta.tags);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sidebar_and_outline_width_clamping_respects_bounds_and_non_finite() {
        assert_eq!(clamp_sidebar_width(40.0), MIN_SIDEBAR_WIDTH_PX);
        assert_eq!(clamp_sidebar_width(260.0), 260.0);
        assert_eq!(clamp_sidebar_width(900.0), MAX_SIDEBAR_WIDTH_PX);
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH_PX);
        assert_eq!(clamp_sidebar_width(f32::INFINITY), DEFAULT_SIDEBAR_WIDTH_PX);

        assert_eq!(clamp_outline_width(20.0), MIN_OUTLINE_WIDTH_PX);
        assert_eq!(clamp_outline_width(220.0), 220.0);
        assert_eq!(clamp_outline_width(800.0), MAX_OUTLINE_WIDTH_PX);
        assert_eq!(clamp_outline_width(f32::NAN), DEFAULT_OUTLINE_WIDTH_PX);
        assert_eq!(
            clamp_outline_width(f32::NEG_INFINITY),
            DEFAULT_OUTLINE_WIDTH_PX
        );
    }

    #[test]
    fn rail_visibility_auto_collapses_below_breakpoint_and_respects_manual_toggle() {
        let mut outline = RailVisibility::new(false);
        assert!(!outline.is_visible(1200.0, NARROW_OUTLINE_BREAKPOINT_PX));

        // Opening outline while wide shows it wide, and auto-collapses when narrowed < 960px.
        outline.toggle(1200.0, NARROW_OUTLINE_BREAKPOINT_PX);
        assert!(outline.is_visible(1200.0, NARROW_OUTLINE_BREAKPOINT_PX));
        assert!(!outline.is_visible(900.0, NARROW_OUTLINE_BREAKPOINT_PX));

        // Explicitly toggling while narrow overrides auto-collapse on the very first click.
        outline.toggle(900.0, NARROW_OUTLINE_BREAKPOINT_PX);
        assert!(outline.is_visible(900.0, NARROW_OUTLINE_BREAKPOINT_PX));

        // Toggling again or closing hides it and clears narrow override.
        outline.toggle(900.0, NARROW_OUTLINE_BREAKPOINT_PX);
        assert!(!outline.is_visible(900.0, NARROW_OUTLINE_BREAKPOINT_PX));
        assert!(!outline.is_visible(1200.0, NARROW_OUTLINE_BREAKPOINT_PX));

        // Sidebar starts open: visible when wide, auto-collapses < 680px, opens on 1 narrow click.
        let mut sidebar = RailVisibility::new(true);
        assert!(sidebar.resolve(900.0, NARROW_SIDEBAR_BREAKPOINT_PX));
        assert!(!sidebar.resolve(600.0, NARROW_SIDEBAR_BREAKPOINT_PX));
        sidebar.toggle(600.0, NARROW_SIDEBAR_BREAKPOINT_PX);
        assert!(sidebar.resolve(600.0, NARROW_SIDEBAR_BREAKPOINT_PX));

        // Widening back above the breakpoint clears narrow_override so narrowing again auto-collapses.
        assert!(sidebar.resolve(900.0, NARROW_SIDEBAR_BREAKPOINT_PX));
        assert!(!sidebar.resolve(600.0, NARROW_SIDEBAR_BREAKPOINT_PX));

        sidebar.close();
        assert!(!sidebar.resolve(900.0, NARROW_SIDEBAR_BREAKPOINT_PX));
    }

    #[test]
    fn duplicate_page_title_and_filename_increments_and_avoids_collisions() {
        let (t1, f1) = duplicate_page_title_and_filename("Architecture Spec", &[]);
        assert_eq!(t1, "Architecture Spec (Copy)");
        assert_eq!(f1, "architecture-spec-copy.md");

        let existing = vec![
            "architecture-spec.md".to_string(),
            "Architecture-Spec-Copy.md".to_string(),
        ];
        let (t2, f2) = duplicate_page_title_and_filename("Architecture Spec", &existing);
        assert_eq!(t2, "Architecture Spec (Copy 2)");
        assert_eq!(f2, "architecture-spec-copy-2.md");

        let existing_more = vec![
            "architecture-spec-copy.md".to_string(),
            "architecture-spec-copy-2.md".to_string(),
        ];
        let (t3, f3) = duplicate_page_title_and_filename("Architecture Spec", &existing_more);
        assert_eq!(t3, "Architecture Spec (Copy 3)");
        assert_eq!(f3, "architecture-spec-copy-3.md");

        let (blank_t, blank_f) = duplicate_page_title_and_filename("   ", &[]);
        assert_eq!(blank_t, "Untitled Page (Copy)");
        assert_eq!(blank_f, "untitled-page-copy.md");
    }

    #[test]
    fn top_bar_height_and_responsive_breakpoints_stay_aligned() {
        const {
            assert!(TOP_BAR_HEIGHT_PX == BezelTheme::TITLEBAR_HEIGHT);
            assert!(COMPACT_TOP_BAR_BREAKPOINT_PX < NARROW_SIDEBAR_BREAKPOINT_PX);
            assert!(NARROW_SIDEBAR_BREAKPOINT_PX < NARROW_OUTLINE_BREAKPOINT_PX);
        }
    }
}
