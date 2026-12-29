use crate::file_preview_pane::language_icon_and_color;
use crate::theme::{AppThemeState, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, CursorStyle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window,
    div,
};
use term_core::{FileEntry, collect_git_modified_paths, list_directory};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Which side panel edge is actively being mouse-drag resized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidePanelResizeTarget {
    Explorer,
    Companion,
}

/// Flat visible tree row ready for fast rendering.
#[derive(Debug, Clone)]
pub struct VisibleTreeRow {
    pub entry: FileEntry,
    pub depth: usize,
    pub expanded: bool,
}

/// State for the toggleable VS Code-style File Explorer sidebar shared across all 4 layouts.
/// Clicking a file opens it as a new color-coded `FilePreviewPaneView` split pane.
pub struct FilesAndViewerState {
    pub root_dir: PathBuf,
    pub expanded_dirs: HashSet<PathBuf>,
    pub children_cache: HashMap<PathBuf, Vec<FileEntry>>,
    pub git_modified: HashSet<PathBuf>,
    pub selected_path: Option<PathBuf>,
    pub dirty: bool,
}

impl FilesAndViewerState {
    pub fn new(root_dir: PathBuf, _show_hidden: bool) -> Self {
        Self {
            root_dir,
            expanded_dirs: HashSet::new(),
            children_cache: HashMap::new(),
            git_modified: HashSet::new(),
            selected_path: None,
            dirty: true,
        }
    }

    pub fn set_root_if_open(&mut self, next_root: PathBuf, show_hidden: bool, open: bool) {
        if self.root_dir != next_root && next_root.is_dir() {
            self.root_dir = next_root;
            self.expanded_dirs.clear();
            self.children_cache.clear();
            self.dirty = true;
        }
        if open && self.dirty {
            self.refresh(show_hidden);
        }
    }

    pub fn refresh(&mut self, show_hidden: bool) {
        self.dirty = false;
        self.git_modified = collect_git_modified_paths(&self.root_dir);
        let root_entries = list_directory(&self.root_dir, show_hidden, &self.git_modified);
        self.children_cache.clear();
        self.children_cache
            .insert(self.root_dir.clone(), root_entries);
        let expanded: Vec<PathBuf> = self.expanded_dirs.iter().cloned().collect();
        for dir in expanded {
            if dir.is_dir() {
                let kids = list_directory(&dir, show_hidden, &self.git_modified);
                self.children_cache.insert(dir, kids);
            }
        }
    }

    pub fn toggle_dir(&mut self, dir: &Path, show_hidden: bool) {
        if !self.expanded_dirs.remove(dir) {
            self.expanded_dirs.insert(dir.to_path_buf());
            let kids = list_directory(dir, show_hidden, &self.git_modified);
            self.children_cache.insert(dir.to_path_buf(), kids);
        }
    }

    pub fn visible_rows(&self) -> Vec<VisibleTreeRow> {
        let mut out = Vec::new();
        self.collect_rows(&self.root_dir, 0, &mut out);
        out
    }

    fn collect_rows(&self, dir: &Path, depth: usize, out: &mut Vec<VisibleTreeRow>) {
        let Some(entries) = self.children_cache.get(dir) else {
            return;
        };
        for entry in entries {
            let expanded = entry.is_dir && self.expanded_dirs.contains(&entry.path);
            out.push(VisibleTreeRow {
                entry: entry.clone(),
                depth,
                expanded,
            });
            if expanded && depth < 8 {
                self.collect_rows(&entry.path, depth + 1, out);
            }
        }
    }
}

/// Renders the docked VS Code-style File Explorer sidebar at its FULL fixed width
/// (`full_width_px`) so animating the outer clip drawer never wraps or squishes rows.
/// When `top_clearance_px > 0.0`, reserves a pure empty macOS titlebar drag band
/// above the `28px` Explorer section header so traffic lights never collide with text.
#[allow(clippy::too_many_arguments)]
pub fn render_file_explorer_panel<V: 'static>(
    files: &FilesAndViewerState,
    full_width_px: f32,
    card_radius: Pixels,
    seamless: bool,
    top_clearance_px: f32,
    is_resizing: bool,
    on_toggle_dir: impl Fn(&mut V, PathBuf, &mut Context<V>) + Copy + 'static,
    on_open_file: impl Fn(&mut V, PathBuf, &mut Window, &mut Context<V>) + Copy + 'static,
    on_refresh: impl Fn(&mut V, &mut Context<V>) + Copy + 'static,
    on_close: impl Fn(&mut V, &mut Context<V>) + Copy + 'static,
    on_begin_resize: impl Fn(&mut V, f32, &mut Context<V>) + Copy + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();
    let root_name = files
        .root_dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Explorer")
        .to_string()
        .to_uppercase();

    let rows = files.visible_rows();
    let hover_bg = tokens.hover_bg;
    let active_bg = tokens.active_bg;
    let border_strong = tokens.border_strong;

    let list_body = div()
        .id("files-tree-scroll")
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_y_scrollbar()
        .py(px(4.0))
        .flex()
        .flex_col()
        .children(rows.into_iter().map(|row| {
            let selected = files.selected_path.as_ref() == Some(&row.entry.path);
            let path = row.entry.path.clone();
            let is_dir = row.entry.is_dir;
            let indent = (row.depth as f32) * 12.0;
            let (icon_name, icon_color) = if is_dir {
                (
                    if row.expanded {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    },
                    tokens.text_muted,
                )
            } else {
                language_icon_and_color(&row.entry.name, &tokens)
            };
            let row_key = SharedString::from(format!("file-row-{}", path.display()));

            div()
                .id(row_key)
                .w_full()
                .h((tokens.row_height - px(4.0)).max(px(21.0)))
                .pl(px(10.0 + indent))
                .pr(px(10.0))
                .when(selected, |d| d.bg(active_bg))
                .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if is_dir {
                        on_toggle_dir(this, path.clone(), cx);
                    } else {
                        on_open_file(this, path.clone(), window, cx);
                    }
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(if is_dir {
                            Icon::new(if row.expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(10.5))
                            .flex_none()
                            .text_color(tokens.text_faint)
                            .into_any_element()
                        } else {
                            div().w(px(10.5)).flex_none().into_any_element()
                        })
                        .child(
                            Icon::new(icon_name)
                                .size(px(12.5))
                                .flex_none()
                                .text_color(icon_color),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if selected {
                                    tokens.text
                                } else if row.entry.git_modified {
                                    kt.warning
                                } else if is_dir {
                                    tokens.text.opacity(0.92)
                                } else {
                                    tokens.text_muted
                                })
                                .child(row.entry.name),
                        ),
                )
                .when(row.entry.git_modified, |el| {
                    el.child(
                        div()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(kt.warning)
                            .child("M"),
                    )
                })
        }));

    let card = div()
        .w(px(full_width_px))
        .h_full()
        .flex_none()
        .when(!seamless, |d| d.rounded(card_radius))
        .bg(tokens.rail_bg)
        .when(seamless, |d| d.border_r_1().border_color(tokens.border_subtle))
        .when(!seamless, |d| d.border_1().border_color(tokens.border_subtle))
        .flex()
        .flex_col()
        .overflow_hidden()
        .when(top_clearance_px > 0.5, |d| {
            d.child(div().h(px(top_clearance_px)).w_full().flex_none())
        })
        .child(
            div()
                .h(px(28.0))
                .px(px(10.0))
                .flex_none()
                .border_b_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text.opacity(0.76))
                        .child(root_name),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            div()
                                .id("files-refresh-btn")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(|w, cx| Tooltip::new("Refresh explorer").build(w, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_refresh(this, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::RefreshCw)
                                        .size(px(11.0))
                                        .text_color(tokens.text_muted),
                                ),
                        )
                        .child(
                            div()
                                .id("files-close-btn")
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(|w, cx| Tooltip::new("Hide Explorer (⌃⌘E)").build(w, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_close(this, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    Icon::new(IconName::X)
                                        .size(px(11.0))
                                        .text_color(tokens.text_muted),
                                ),
                        ),
                ),
        )
        .child(list_body);

    let handle = if seamless {
        div()
            .id("files-resize-edge")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(6.0))
            .cursor(CursorStyle::ResizeLeftRight)
            .flex()
            .justify_end()
            .group("files-resize")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    on_begin_resize(this, f32::from(ev.position.x), cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(1.0))
                    .h_full()
                    .when(is_resizing, |d| d.bg(border_strong))
                    .group_hover("files-resize", move |s| s.bg(border_strong)),
            )
    } else {
        div()
            .id("files-resize-edge")
            .w(px(6.0))
            .h_full()
            .flex_none()
            .cursor(CursorStyle::ResizeLeftRight)
            .flex()
            .items_center()
            .justify_center()
            .group("files-resize")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    on_begin_resize(this, f32::from(ev.position.x), cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(1.0))
                    .h_full()
                    .when(is_resizing, |d| d.bg(border_strong))
                    .group_hover("files-resize", move |s| s.bg(border_strong)),
            )
    };

    div()
        .relative()
        .h_full()
        .flex_none()
        .flex()
        .flex_row()
        .child(card)
        .child(handle)
        .into_any_element()
}
