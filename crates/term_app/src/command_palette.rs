use crate::actions::{PaletteNextFilter, PalettePrevFilter};
use crate::file_preview_pane::language_icon_and_color;
use crate::motion::{modal_spring, spring_f32};
use crate::shell::ShellView;
use crate::theme::{
    AppThemeState, DESIGN_SCHEMAS, THEME_PACKS, ThemeTokens, modal_shadows, px, rgb_hex,
    theme_pack_by_id,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, Hsla, InteractiveElement,
    IntoElement, MouseButton, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use term_core::{Direction, LayoutMode, TabId};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PaletteFilter {
    #[default]
    All,
    Commands,
    Files,
    Layouts,
    Themes,
}

impl PaletteFilter {
    pub const ALL: &[Self] = &[
        Self::All,
        Self::Commands,
        Self::Files,
        Self::Layouts,
        Self::Themes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Commands => "Commands",
            Self::Files => "Files",
            Self::Layouts => "Layouts",
            Self::Themes => "Themes",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|f| *f == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteSection {
    Actions,
    Files,
    Tabs,
    Layouts,
    Schemas,
    Themes,
}

impl PaletteSection {
    pub fn heading(self) -> &'static str {
        match self {
            Self::Actions => "ACTIONS",
            Self::Files => "FILES",
            Self::Tabs => "TABS",
            Self::Layouts => "LAYOUTS",
            Self::Schemas => "DESIGN SCHEMAS",
            Self::Themes => "COLOR SCHEMES",
        }
    }
}

#[derive(Clone)]
pub enum PaletteIcon {
    Glyph(IconName),
    File { name: String },
    Swatches([Hsla; 3]),
}

#[derive(Clone)]
pub enum PaletteAction {
    SetLayout(LayoutMode),
    ApplyDesignSchema(&'static str),
    ApplyTheme(&'static str),
    OpenFile(PathBuf),
    SaveFile,
    NewTab,
    SplitRight,
    SplitDown,
    MovePane(Direction),
    RebalancePanes,
    ToggleMaximize,
    ToggleFiles,
    ToggleFind,
    OpenSettings,
    CheckForUpdates,
    SelectTab(TabId),
}

#[derive(Clone)]
pub struct PaletteItem {
    pub section: PaletteSection,
    pub label: String,
    pub detail: String,
    pub icon: PaletteIcon,
    pub shortcut: Option<&'static str>,
    pub is_active: bool,
    pub action: PaletteAction,
}

pub struct CommandPaletteState {
    pub input: Entity<InputState>,
    pub query: String,
    pub filter: PaletteFilter,
    pub selected: usize,
    pub scroll: ScrollHandle,
    pub cached_files: Vec<PathBuf>,
    _input_sub: Subscription,
}

impl CommandPaletteState {
    pub fn new(window: &mut Window, cx: &mut Context<ShellView>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search commands, files, layouts, or themes…")
        });
        let sub = cx.subscribe(&input, |shell, input_entity, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev {
                let next = input_entity.read(cx).value().to_string();
                if shell.command_palette.query != next {
                    shell.command_palette.query = next;
                    shell.command_palette.selected = 0;
                    shell.command_palette.scroll.scroll_to_item(0);
                    cx.notify();
                }
            }
        });
        Self {
            input,
            query: String::new(),
            filter: PaletteFilter::All,
            selected: 0,
            scroll: ScrollHandle::new(),
            cached_files: Vec::new(),
            _input_sub: sub,
        }
    }

    pub fn prepare_open(&mut self, root_dir: &Path, show_hidden: bool, window: &mut Window, cx: &mut Context<ShellView>) {
        self.query.clear();
        self.filter = PaletteFilter::All;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
        self.cached_files = collect_workspace_files(root_dir, show_hidden, 4, 240);
        self.input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
    }

    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<ShellView>) {
        self.query.clear();
        self.selected = 0;
        self.input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
        });
    }

    pub fn set_filter(&mut self, filter: PaletteFilter) {
        self.filter = filter;
        self.selected = 0;
        self.scroll.scroll_to_item(0);
    }
}

fn collect_workspace_files(root: &Path, show_hidden: bool, max_depth: usize, limit: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= limit {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut kids: Vec<(bool, PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == "target" || name == "node_modules" || name == "dist" {
                continue;
            }
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            kids.push((is_dir, path));
        }
        kids.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (is_dir, path) in kids {
            if is_dir {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
            } else {
                out.push(path);
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    out
}

fn match_score(query: &str, label: &str, detail: &str, section: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let lbl = label.to_lowercase();
    let det = detail.to_lowercase();
    let sec = section.to_lowercase();
    let hay = format!("{lbl} {det} {sec}");
    let mut score = 0i32;
    for tok in q.split_whitespace() {
        if lbl == tok {
            score += 120;
        } else if lbl.starts_with(tok) {
            score += 80;
        } else if lbl.contains(&format!(" {tok}")) || lbl.contains(&format!("/{tok}")) || lbl.contains(&format!("-{tok}")) {
            score += 56;
        } else if lbl.contains(tok) {
            score += 36;
        } else if hay.contains(tok) {
            score += 14;
        } else {
            return None;
        }
    }
    Some(score)
}

pub fn build_palette_items(shell: &ShellView, cx: &Context<ShellView>) -> Vec<PaletteItem> {
    let settings = &cx.global::<AppThemeState>().settings;
    let active_layout = settings.layout;
    let active_schema = settings.design_schema_id.as_str();
    let active_theme = settings.theme_id.as_str();
    let active_tab_id = shell.workspace.active_tab_id;
    let filter = shell.command_palette.filter;
    let query = shell.command_palette.query.as_str();
    let has_query = !query.trim().is_empty();
    let has_active_editor = shell.focused_is_editable_file();

    let mut all: Vec<(i32, usize, PaletteItem)> = Vec::new();
    let mut seq = 0usize;
    let mut push = |item: PaletteItem| -> bool {
        if let Some(score) = match_score(query, &item.label, &item.detail, item.section.heading()) {
            all.push((score, seq, item));
            seq += 1;
            true
        } else {
            false
        }
    };

    if matches!(filter, PaletteFilter::All | PaletteFilter::Commands) {
        let mut actions = vec![
            PaletteItem {
                section: PaletteSection::Actions,
                label: "New terminal tab".into(),
                detail: "Open a shell tab in the current directory".into(),
                icon: PaletteIcon::Glyph(IconName::Plus),
                shortcut: Some("⌘T"),
                is_active: false,
                action: PaletteAction::NewTab,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Toggle File Explorer".into(),
                detail: "Show or hide the VS Code-style sidebar".into(),
                icon: PaletteIcon::Glyph(IconName::PanelLeft),
                shortcut: Some("⌃⌘E"),
                is_active: shell.files_open,
                action: PaletteAction::ToggleFiles,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Split pane right".into(),
                detail: "Open a terminal beside the active pane".into(),
                icon: PaletteIcon::Glyph(IconName::Columns2),
                shortcut: Some("⌘D"),
                is_active: false,
                action: PaletteAction::SplitRight,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Split pane down".into(),
                detail: "Open a terminal below the active pane".into(),
                icon: PaletteIcon::Glyph(IconName::Rows2),
                shortcut: Some("⌘⇧D"),
                is_active: false,
                action: PaletteAction::SplitDown,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Maximize or restore pane".into(),
                detail: "Zoom the focused pane to fill the workspace".into(),
                icon: PaletteIcon::Glyph(IconName::Maximize2),
                shortcut: Some("⌘⇧↵"),
                is_active: false,
                action: PaletteAction::ToggleMaximize,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Rebalance split panes".into(),
                detail: "Equalize all split ratios in the active tab".into(),
                icon: PaletteIcon::Glyph(IconName::LayoutGrid),
                shortcut: Some("⌃⌥⌘="),
                is_active: false,
                action: PaletteAction::RebalancePanes,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Find in terminal".into(),
                detail: "Search scrollback in the focused terminal".into(),
                icon: PaletteIcon::Glyph(IconName::Search),
                shortcut: Some("⌘F"),
                is_active: false,
                action: PaletteAction::ToggleFind,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Settings".into(),
                detail: "Layouts, themes, typography, opacity, and tuning".into(),
                icon: PaletteIcon::Glyph(IconName::Settings),
                shortcut: Some("⌘,"),
                is_active: false,
                action: PaletteAction::OpenSettings,
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Check for updates".into(),
                detail: "Sync latest TermEmu release from GitHub".into(),
                icon: PaletteIcon::Glyph(IconName::RefreshCw),
                shortcut: None,
                is_active: false,
                action: PaletteAction::CheckForUpdates,
            },
        ];
        if has_active_editor {
            actions.insert(
                0,
                PaletteItem {
                    section: PaletteSection::Actions,
                    label: "Save active file".into(),
                    detail: "Write editor buffer changes to disk".into(),
                    icon: PaletteIcon::Glyph(IconName::Save),
                    shortcut: Some("⌘S"),
                    is_active: false,
                    action: PaletteAction::SaveFile,
                },
            );
        }
        actions.extend([
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane left".into(),
                detail: "Swap focused pane with neighbor to the left".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowLeft),
                shortcut: Some("⌃⌥⌘←"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Left),
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane right".into(),
                detail: "Swap focused pane with neighbor to the right".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowRight),
                shortcut: Some("⌃⌥⌘→"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Right),
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane up".into(),
                detail: "Swap focused pane with neighbor above".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowUp),
                shortcut: Some("⌃⌥⌘↑"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Up),
            },
            PaletteItem {
                section: PaletteSection::Actions,
                label: "Move pane down".into(),
                detail: "Swap focused pane with neighbor below".into(),
                icon: PaletteIcon::Glyph(IconName::ArrowDown),
                shortcut: Some("⌃⌥⌘↓"),
                is_active: false,
                action: PaletteAction::MovePane(Direction::Down),
            },
        ]);
        for item in actions {
            push(item);
        }

        if shell.workspace.tabs.len() > 1 || has_query {
            for tab in &shell.workspace.tabs {
                push(PaletteItem {
                    section: PaletteSection::Tabs,
                    label: tab.display_title(),
                    detail: tab.subtitle(),
                    icon: PaletteIcon::Glyph(IconName::Terminal),
                    shortcut: None,
                    is_active: tab.id == active_tab_id,
                    action: PaletteAction::SelectTab(tab.id),
                });
            }
        }
    }

    if matches!(filter, PaletteFilter::All | PaletteFilter::Layouts) {
        let layouts = [
            (
                LayoutMode::Rail,
                "Rail",
                "Left translucent sidebar; compacts to icons when Files opens",
                IconName::PanelLeft,
            ),
            (
                LayoutMode::Float,
                "Float",
                "Top floating glass pill over full-bleed canvas",
                IconName::PanelTop,
            ),
            (
                LayoutMode::Studio,
                "Studio",
                "Unified top tab bar with seamless hairline splits",
                IconName::AppWindow,
            ),
            (
                LayoutMode::Dock,
                "Dock",
                "Bottom centered glass dock with expanding + actions",
                IconName::PanelBottom,
            ),
        ];
        for (mode, name, detail, icon) in layouts {
            push(PaletteItem {
                section: PaletteSection::Layouts,
                label: name.into(),
                detail: detail.into(),
                icon: PaletteIcon::Glyph(icon),
                shortcut: Some("⌃⌘L"),
                is_active: mode == active_layout,
                action: PaletteAction::SetLayout(mode),
            });
        }
    }

    if matches!(filter, PaletteFilter::All | PaletteFilter::Files) {
        let file_limit = if filter == PaletteFilter::Files || has_query {
            40
        } else {
            6
        };
        let mut added = 0usize;
        for path in &shell.command_palette.cached_files {
            if !has_query && added >= file_limit {
                break;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let rel = path
                .parent()
                .and_then(|p| p.strip_prefix(&shell.files.root_dir).ok())
                .map(|r| {
                    let s = r.to_string_lossy();
                    if s.is_empty() {
                        shell
                            .files
                            .root_dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("workspace")
                            .to_string()
                    } else {
                        s.into_owned()
                    }
                })
                .unwrap_or_default();
            if push(PaletteItem {
                section: PaletteSection::Files,
                label: name.clone(),
                detail: rel,
                icon: PaletteIcon::File { name },
                shortcut: None,
                is_active: false,
                action: PaletteAction::OpenFile(path.clone()),
            }) {
                added += 1;
            }
        }
    }

    if matches!(filter, PaletteFilter::All | PaletteFilter::Themes) {
        for schema in DESIGN_SCHEMAS {
            let pack = theme_pack_by_id(schema.theme_id);
            push(PaletteItem {
                section: PaletteSection::Schemas,
                label: schema.name.into(),
                detail: schema.tagline.into(),
                icon: PaletteIcon::Swatches([
                    rgb_hex(pack.term_bg),
                    rgb_hex(pack.ansi[4]),
                    rgb_hex(pack.ansi[5]),
                ]),
                shortcut: None,
                is_active: schema.id == active_schema,
                action: PaletteAction::ApplyDesignSchema(schema.id),
            });
        }
        for pack in THEME_PACKS {
            push(PaletteItem {
                section: PaletteSection::Themes,
                label: pack.name.into(),
                detail: format!("{} · {}", pack.category.label(), pack.subtitle),
                icon: PaletteIcon::Swatches([
                    rgb_hex(pack.term_bg),
                    rgb_hex(pack.ansi[4]),
                    rgb_hex(pack.ansi[2]),
                ]),
                shortcut: None,
                is_active: pack.id == active_theme,
                action: PaletteAction::ApplyTheme(pack.id),
            });
        }
    }

    if has_query {
        all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    }
    let cap = if filter == PaletteFilter::All && !has_query {
        48
    } else {
        40
    };
    all.into_iter().take(cap).map(|(_, _, item)| item).collect()
}

/// Maps a logical selected item index to its visual child index in the scrollable
/// column (accounting for inserted section headers when browsing unfiltered).
pub fn visual_index_for_selection(items: &[PaletteItem], selected: usize, grouped: bool) -> usize {
    if !grouped {
        return selected;
    }
    let mut visual = 0usize;
    let mut last_sec: Option<PaletteSection> = None;
    for (idx, item) in items.iter().enumerate() {
        if last_sec != Some(item.section) {
            last_sec = Some(item.section);
            visual += 1;
        }
        if idx == selected {
            return visual;
        }
        visual += 1;
    }
    0
}

pub fn render_command_palette(
    shell: &ShellView,
    open: bool,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> Option<AnyElement> {
    let open_t = spring_f32(
        "cmd-palette-open-t",
        if open { 1.0 } else { 0.0 },
        modal_spring(),
        window,
        cx,
    );
    if !open && open_t <= 0.015 {
        return None;
    }
    let t = open_t.clamp(0.0, 1.0);
    let tokens = cx.global::<AppThemeState>().tokens.clone();
    let kt = cx.theme().clone();
    let is_dock = cx.global::<AppThemeState>().settings.layout == LayoutMode::Dock;
    let active_layout = cx.global::<AppThemeState>().settings.layout.label();
    let active_theme_name = theme_pack_by_id(&cx.global::<AppThemeState>().settings.theme_id).name;

    let items = build_palette_items(shell, cx);
    let total = items.len();
    let sel = if total == 0 {
        0
    } else {
        shell.command_palette.selected.min(total - 1)
    };
    let grouped = shell.command_palette.filter == PaletteFilter::All
        && shell.command_palette.query.trim().is_empty();
    let hover_bg = tokens.hover_bg;
    let active_bg = tokens.active_bg;
    let filter_active = shell.command_palette.filter;

    let mut rows: Vec<AnyElement> = Vec::new();
    if items.is_empty() {
        rows.push(
            div()
                .w_full()
                .py(px(36.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(
                    Icon::new(IconName::Search)
                        .size(px(18.0))
                        .text_color(tokens.text_faint.opacity(0.65)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text_muted)
                        .child("No matching commands"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(tokens.text_faint)
                        .child("Try another keyword or press Tab to switch filters"),
                )
                .into_any_element(),
        );
    } else {
        let mut last_sec: Option<PaletteSection> = None;
        for (idx, item) in items.into_iter().enumerate() {
            if grouped && last_sec != Some(item.section) {
                let first_group = last_sec.is_none();
                last_sec = Some(item.section);
                rows.push(
                    div()
                        .w_full()
                        .pt(px(if first_group { 4.0 } else { 10.0 }))
                        .pb(px(3.0))
                        .px(px(10.0))
                        .text_size(px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tokens.text_faint)
                        .child(item.section.heading())
                        .into_any_element(),
                );
            }
            let is_sel = idx == sel;
            let action = item.action.clone();
            let icon_tile = render_palette_icon(&item.icon, is_sel, &tokens);

            rows.push(
                div()
                    .id(SharedString::from(format!("pal-item-{idx}")))
                    .w_full()
                    .h(px(38.0))
                    .px(px(9.0))
                    .rounded(px(8.0))
                    .when(is_sel, |d| {
                        d.bg(active_bg)
                            .border_1()
                            .border_color(tokens.border_subtle)
                    })
                    .when(!is_sel, |d| {
                        d.border_1()
                            .border_color(gpui_kit::transparent_black())
                            .hover(move |s| s.bg(hover_bg))
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.execute_palette_action(action.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(icon_tile)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(0.5))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(if is_sel || item.is_active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if is_sel {
                                                tokens.text
                                            } else {
                                                tokens.text.opacity(0.92)
                                            })
                                            .truncate()
                                            .child(item.label),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(tokens.text_faint)
                                            .truncate()
                                            .child(item.detail),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_none()
                            .when(item.is_active, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(kt.success)
                                        .child(
                                            Icon::new(IconName::Check)
                                                .size(px(11.0))
                                                .text_color(kt.success),
                                        )
                                        .child("Active"),
                                )
                            })
                            .when_some(item.shortcut, |d, sc| d.child(Kbd::label(sc))),
                    )
                    .into_any_element(),
            );
        }
    }

    let filter_pills = div()
        .h(px(34.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(tokens.border_subtle.opacity(0.85))
        .flex()
        .items_center()
        .gap(px(4.0))
        .children(PaletteFilter::ALL.iter().map(|&f| {
            let active = f == filter_active;
            div()
                .id(SharedString::from(format!("pal-flt-{}", f.label())))
                .h(px(22.0))
                .px(px(9.0))
                .rounded_full()
                .when(active, |d| {
                    d.bg(active_bg)
                        .border_1()
                        .border_color(tokens.border_subtle)
                })
                .when(!active, |d| {
                    d.border_1()
                        .border_color(gpui_kit::transparent_black())
                        .hover(move |s| s.bg(hover_bg))
                })
                .flex()
                .items_center()
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active {
                    tokens.text
                } else {
                    tokens.text_muted
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.command_palette.set_filter(f);
                    window.focus(&this.command_palette.input.read(cx).focus_handle(cx), cx);
                    cx.notify();
                }))
                .child(f.label())
        }));

    let footer_hint = |key: &'static str, label: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(Kbd::label(key))
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(tokens.text_faint)
                    .child(label),
            )
    };

    Some(
        div()
            .id("palette-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(px(if is_dock { 46.0 } else { 0.0 }))
            .overflow_hidden()
            .bg(Hsla::black().opacity((if is_dock { 0.24 } else { 0.32 }) * t))
            .when(is_dock, |d| d.pb(px(12.0)).items_end())
            .when(!is_dock, |d| d.pt(px(82.0 - 14.0 * (1.0 - t))).items_start())
            .flex()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
            )
            .child(
                div()
                    .id("palette-card")
                    .key_context("CommandPalette")
                    .relative()
                    .when(is_dock, |d| d.top(px((1.0 - t) * 76.0)))
                    .w(px(580.0))
                    .max_h(px(476.0))
                    .rounded(px(14.0))
                    .opacity(t)
                    .bg(tokens.surface_dialog)
                    .border_1()
                    .border_color(tokens.border_strong)
                    .shadow(modal_shadows())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_action(cx.listener(|this, _: &PaletteNextFilter, window, cx| {
                        let next = this.command_palette.filter.next();
                        this.command_palette.set_filter(next);
                        window.focus(&this.command_palette.input.read(cx).focus_handle(cx), cx);
                        cx.notify();
                    }))
                    .on_action(cx.listener(|this, _: &PalettePrevFilter, window, cx| {
                        let prev = this.command_palette.filter.prev();
                        this.command_palette.set_filter(prev);
                        window.focus(&this.command_palette.input.read(cx).focus_handle(cx), cx);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Search bar with real gpui-kit Input
                    .child(
                        div()
                            .h(px(50.0))
                            .px(px(14.0))
                            .border_b_1()
                            .border_color(tokens.border_subtle.opacity(0.85))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(15.0))
                                    .flex_none()
                                    .text_color(tokens.text_muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        Input::new(&shell.command_palette.input)
                                            .appearance(false)
                                            .bordered(false)
                                            .cleanable(true)
                                            .text_size(px(14.0)),
                                    ),
                            )
                            .when(!shell.command_palette.query.trim().is_empty(), |d| {
                                d.child(
                                    div()
                                        .px(px(6.0))
                                        .h(px(18.0))
                                        .rounded(px(4.0))
                                        .bg(active_bg)
                                        .flex()
                                        .items_center()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.0))
                                        .text_color(tokens.text_muted)
                                        .child(total.to_string()),
                                )
                            })
                            .child(Kbd::label("Esc")),
                    )
                    // Filter tabs
                    .child(filter_pills)
                    // Grouped scrollable list (fits 8 crisp full rows cleanly before scrolling)
                    .child(
                        div()
                            .id("palette-list-scroll")
                            .track_scroll(&shell.command_palette.scroll)
                            .flex_1()
                            .min_h_0()
                            .max_h(px(346.0))
                            .overflow_y_scrollbar()
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .children(rows),
                    )
                    // Raycast / Linear keyboard footer bar
                    .child(
                        div()
                            .h(px(32.0))
                            .px(px(12.0))
                            .border_t_1()
                            .border_color(tokens.border_subtle.opacity(0.85))
                            .bg(Hsla::black().opacity(0.10))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.0))
                                    .child(footer_hint("↑↓", "Navigate"))
                                    .child(footer_hint("↵", "Run"))
                                    .child(footer_hint("⇥", "Filter"))
                                    .child(footer_hint("Esc", "Close")),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_faint)
                                    .truncate()
                                    .child(format!("{active_layout} · {active_theme_name}")),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

fn render_palette_icon(icon: &PaletteIcon, is_sel: bool, tokens: &ThemeTokens) -> AnyElement {
    let tile_bg = if is_sel {
        tokens.hover_bg
    } else {
        tokens.border_subtle.opacity(0.65)
    };
    match icon {
        PaletteIcon::Glyph(name) => div()
            .w(px(24.0))
            .h(px(24.0))
            .flex_none()
            .rounded(px(6.0))
            .bg(tile_bg)
            .border_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(*name)
                    .size(px(13.0))
                    .text_color(if is_sel {
                        tokens.text
                    } else {
                        tokens.text_muted
                    }),
            )
            .into_any_element(),
        PaletteIcon::File { name } => {
            let (ico, col) = language_icon_and_color(name, tokens);
            div()
                .w(px(24.0))
                .h(px(24.0))
                .flex_none()
                .rounded(px(6.0))
                .bg(tile_bg)
                .border_1()
                .border_color(tokens.border_subtle)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(ico).size(px(13.0)).text_color(col))
                .into_any_element()
        }
        PaletteIcon::Swatches(colors) => div()
            .w(px(24.0))
            .h(px(24.0))
            .flex_none()
            .rounded(px(6.0))
            .bg(colors[0])
            .border_1()
            .border_color(tokens.border_strong)
            .flex()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(colors[1]))
            .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(colors[2]))
            .into_any_element(),
    }
}
