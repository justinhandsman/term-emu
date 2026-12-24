use crate::agent::AgentBackend;
use crate::split_tree::{MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneId, SplitAxis, SplitNode};
use crate::workspace::PaneDescriptor;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use uuid::Uuid;

const MAX_DISCOVERY_READ_BYTES: u64 = 256 * 1024;
const MAX_TMUX_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_DISCOVERED_TASKS_PER_SOURCE: usize = 64;
const MAX_TMUX_SESSION_NAME_LEN: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutPaneTemplate {
    Terminal,
    Agent,
    ApiClient,
    DbClient,
    DiffView,
    FileExplorer,
    CodeEditor,
    Browser,
    Kanban,
    Whiteboard,
    MarkdownEditor,
}

impl LayoutPaneTemplate {
    pub fn label(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Agent => "Agent",
            Self::ApiClient => "API Client",
            Self::DbClient => "DB Client",
            Self::DiffView => "Git Diff",
            Self::FileExplorer => "File Explorer",
            Self::CodeEditor => "Code Editor",
            Self::Browser => "Browser",
            Self::Kanban => "Kanban",
            Self::Whiteboard => "Whiteboard",
            Self::MarkdownEditor => "Markdown",
        }
    }

    pub fn from_descriptor(desc: &PaneDescriptor) -> Self {
        match desc {
            PaneDescriptor::Terminal { .. } => Self::Terminal,
            PaneDescriptor::Agent { .. } => Self::Agent,
            PaneDescriptor::ApiClient { .. } => Self::ApiClient,
            PaneDescriptor::DbClient { .. } => Self::DbClient,
            PaneDescriptor::DiffView { .. }
            | PaneDescriptor::SourceControl { .. }
            | PaneDescriptor::Worktrees { .. } => Self::DiffView,
            PaneDescriptor::FileExplorer { .. } => Self::FileExplorer,
            PaneDescriptor::CodeEditor { .. } | PaneDescriptor::ProjectSearch { .. } => {
                Self::CodeEditor
            }
            PaneDescriptor::Browser { .. } => Self::Browser,
            PaneDescriptor::Kanban { .. } => Self::Kanban,
            PaneDescriptor::Whiteboard { .. } => Self::Whiteboard,
            PaneDescriptor::MarkdownEditor { .. } => Self::MarkdownEditor,
            PaneDescriptor::DesignStudio { .. }
            | PaneDescriptor::Inbox { .. }
            | PaneDescriptor::Automations { .. }
            | PaneDescriptor::SurfaceExtension { .. } => Self::Terminal,
        }
    }

    pub fn to_descriptor(self, root_dir: PathBuf) -> PaneDescriptor {
        match self {
            Self::Terminal => PaneDescriptor::terminal(root_dir),
            Self::Agent => PaneDescriptor::agent(root_dir, AgentBackend::default()),
            Self::ApiClient => PaneDescriptor::api_client(root_dir),
            Self::DbClient => PaneDescriptor::db_client(root_dir, None),
            Self::DiffView => PaneDescriptor::diff_view(root_dir),
            Self::FileExplorer => PaneDescriptor::file_explorer(root_dir),
            Self::CodeEditor => PaneDescriptor::code_editor(root_dir, None, None),
            Self::Browser => PaneDescriptor::browser(root_dir, None),
            Self::Kanban => PaneDescriptor::kanban(root_dir),
            Self::Whiteboard => PaneDescriptor::whiteboard(root_dir, None),
            Self::MarkdownEditor => PaneDescriptor::markdown_editor(root_dir),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LayoutNodeTemplate {
    Leaf(LayoutPaneTemplate),
    Split {
        horizontal: bool,
        ratio: f32,
        first: Box<LayoutNodeTemplate>,
        second: Box<LayoutNodeTemplate>,
    },
}

impl LayoutNodeTemplate {
    pub fn leaf(pane: LayoutPaneTemplate) -> Self {
        Self::Leaf(pane)
    }

    pub fn split(
        horizontal: bool,
        ratio: f32,
        first: LayoutNodeTemplate,
        second: LayoutNodeTemplate,
    ) -> Self {
        let clamped = if ratio.is_finite() {
            ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
        } else {
            0.5
        };
        Self::Split {
            horizontal,
            ratio: clamped,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    pub fn pane_count(&self) -> usize {
        match self {
            Self::Leaf(_) => 1,
            Self::Split { first, second, .. } => first.pane_count() + second.pane_count(),
        }
    }

    pub fn collect_templates(&self, out: &mut Vec<LayoutPaneTemplate>) {
        match self {
            Self::Leaf(t) => out.push(*t),
            Self::Split { first, second, .. } => {
                first.collect_templates(out);
                second.collect_templates(out);
            }
        }
    }

    pub fn sanitize(&mut self) {
        if let Self::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            *ratio = if ratio.is_finite() {
                ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO)
            } else {
                0.5
            };
            first.sanitize();
            second.sanitize();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedWorkspaceLayout {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub builtin: bool,
    pub root: LayoutNodeTemplate,
}

/// Returns the built-in Termy-inspired reusable split layouts.
pub fn builtin_workspace_layouts() -> Vec<SavedWorkspaceLayout> {
    vec![
        SavedWorkspaceLayout {
            id: "builtin-full-stack-dev".to_string(),
            name: "Full-Stack Dev".to_string(),
            description: "Terminal alongside stacked API Client and DB Client".to_string(),
            builtin: true,
            root: LayoutNodeTemplate::split(
                true,
                0.5,
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::Terminal),
                LayoutNodeTemplate::split(
                    false,
                    0.5,
                    LayoutNodeTemplate::leaf(LayoutPaneTemplate::ApiClient),
                    LayoutNodeTemplate::leaf(LayoutPaneTemplate::DbClient),
                ),
            ),
        },
        SavedWorkspaceLayout {
            id: "builtin-agent-review".to_string(),
            name: "Agent + Review".to_string(),
            description: "Coding Agent paired with Git Diff and Terminal".to_string(),
            builtin: true,
            root: LayoutNodeTemplate::split(
                true,
                0.5,
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::Agent),
                LayoutNodeTemplate::split(
                    false,
                    0.55,
                    LayoutNodeTemplate::leaf(LayoutPaneTemplate::DiffView),
                    LayoutNodeTemplate::leaf(LayoutPaneTemplate::Terminal),
                ),
            ),
        },
        SavedWorkspaceLayout {
            id: "builtin-code-terminal".to_string(),
            name: "Code + Terminal".to_string(),
            description: "Code Editor on the left with Terminal on the right".to_string(),
            builtin: true,
            root: LayoutNodeTemplate::split(
                true,
                0.6,
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::CodeEditor),
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::Terminal),
            ),
        },
        SavedWorkspaceLayout {
            id: "builtin-tri-pane-focus".to_string(),
            name: "Tri-Pane Focus".to_string(),
            description: "File Explorer, Code Editor, and Terminal in three columns".to_string(),
            builtin: true,
            root: LayoutNodeTemplate::split(
                true,
                0.22,
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::FileExplorer),
                LayoutNodeTemplate::split(
                    true,
                    0.55,
                    LayoutNodeTemplate::leaf(LayoutPaneTemplate::CodeEditor),
                    LayoutNodeTemplate::leaf(LayoutPaneTemplate::Terminal),
                ),
            ),
        },
    ]
}

/// Captures a list of active tab pane descriptors into a reusable named `SavedWorkspaceLayout`.
pub fn capture_layout_from_panes(name: &str, descriptors: &[PaneDescriptor]) -> SavedWorkspaceLayout {
    let templates: Vec<LayoutPaneTemplate> = if descriptors.is_empty() {
        vec![LayoutPaneTemplate::Terminal]
    } else {
        descriptors
            .iter()
            .map(LayoutPaneTemplate::from_descriptor)
            .collect()
    };
    let root = build_balanced_layout_tree(&templates);
    build_custom_layout(name, root)
}

/// Captures an exact `SplitNode` tree and its pane descriptors into a `SavedWorkspaceLayout`.
pub fn capture_layout_from_split_tree(
    name: &str,
    root: &SplitNode,
    panes: &HashMap<PaneId, PaneDescriptor>,
) -> SavedWorkspaceLayout {
    let template_root = split_node_to_template(root, panes);
    build_custom_layout(name, template_root)
}

fn split_node_to_template(
    node: &SplitNode,
    panes: &HashMap<PaneId, PaneDescriptor>,
) -> LayoutNodeTemplate {
    match node {
        SplitNode::Leaf { pane_id } => {
            let tpl = panes
                .get(pane_id)
                .map(LayoutPaneTemplate::from_descriptor)
                .unwrap_or(LayoutPaneTemplate::Terminal);
            LayoutNodeTemplate::leaf(tpl)
        }
        SplitNode::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } => LayoutNodeTemplate::split(
            *axis == SplitAxis::Horizontal,
            *ratio,
            split_node_to_template(first, panes),
            split_node_to_template(second, panes),
        ),
    }
}

fn build_balanced_layout_tree(templates: &[LayoutPaneTemplate]) -> LayoutNodeTemplate {
    match templates {
        [] => LayoutNodeTemplate::leaf(LayoutPaneTemplate::Terminal),
        [only] => LayoutNodeTemplate::leaf(*only),
        [first, rest @ ..] => {
            let total = templates.len() as f32;
            let ratio = (1.0 / total).clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
            LayoutNodeTemplate::split(
                true,
                ratio,
                LayoutNodeTemplate::leaf(*first),
                build_balanced_layout_tree(rest),
            )
        }
    }
}

fn build_custom_layout(name: &str, mut root: LayoutNodeTemplate) -> SavedWorkspaceLayout {
    root.sanitize();
    let trimmed = name.trim();
    let final_name = if trimmed.is_empty() {
        "Custom Layout".to_string()
    } else {
        trimmed.chars().take(64).collect()
    };
    let slug = slugify(&final_name);
    let short_id = Uuid::new_v4().simple().to_string();
    let short_suffix = &short_id[..8.min(short_id.len())];
    let id = format!("custom-{slug}-{short_suffix}");

    let mut panes = Vec::new();
    root.collect_templates(&mut panes);
    let summary = panes
        .iter()
        .map(|p| p.label())
        .collect::<Vec<_>>()
        .join(" · ");
    let pane_word = if panes.len() == 1 { "pane" } else { "panes" };
    let description = format!("{} {pane_word}: {summary}", panes.len());

    SavedWorkspaceLayout {
        id,
        name: final_name,
        description,
        builtin: false,
        root,
    }
}

fn slugify(text: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "layout".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn layouts_storage_path(root_dir: &Path) -> PathBuf {
    root_dir.join(".term-emu").join("layouts.json")
}

/// Loads built-in layouts followed by any custom layouts persisted at `<root_dir>/.term-emu/layouts.json`.
pub fn load_saved_layouts(root_dir: &Path) -> Vec<SavedWorkspaceLayout> {
    let mut result = builtin_workspace_layouts();
    let mut seen_ids: HashSet<String> = result.iter().map(|l| l.id.clone()).collect();

    let path = layouts_storage_path(root_dir);
    let Some(raw) = read_bounded_utf8(&path, MAX_DISCOVERY_READ_BYTES) else {
        return result;
    };

    let Ok(custom) = serde_json::from_str::<Vec<SavedWorkspaceLayout>>(&raw) else {
        return result;
    };

    for mut layout in custom {
        layout.builtin = false;
        layout.id = layout.id.trim().to_string();
        layout.name = layout.name.trim().to_string();
        layout.root.sanitize();
        if layout.id.is_empty() || layout.name.is_empty() {
            continue;
        }
        if seen_ids.insert(layout.id.clone()) {
            result.push(layout);
        }
    }

    result
}

/// Atomically persists custom (non-builtin) workspace layouts to `<root_dir>/.term-emu/layouts.json`.
pub fn save_custom_layouts(
    root_dir: &Path,
    layouts: &[SavedWorkspaceLayout],
) -> Result<(), String> {
    let path = layouts_storage_path(root_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create layouts directory {}: {err}", parent.display()))?;
    }

    let mut seen_ids = HashSet::new();
    let mut sanitized: Vec<SavedWorkspaceLayout> = Vec::new();
    for layout in layouts {
        if layout.builtin {
            continue;
        }
        let mut item = layout.clone();
        item.builtin = false;
        item.id = item.id.trim().to_string();
        item.name = item.name.trim().to_string();
        item.root.sanitize();
        if item.id.is_empty() || item.name.is_empty() {
            continue;
        }
        if seen_ids.insert(item.id.clone()) {
            sanitized.push(item);
        }
    }

    let json = serde_json::to_string_pretty(&sanitized)
        .map_err(|err| format!("failed to serialize workspace layouts: {err}"))?;

    let tmp_name = format!(
        ".layouts.json.tmp-{}-{}",
        std::process::id(),
        Uuid::new_v4().simple()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, json)
        .map_err(|err| format!("failed to write temp layouts file {}: {err}", tmp_path.display()))?;
    fs::rename(&tmp_path, &path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        format!(
            "failed to rename temp layouts file {} -> {}: {err}",
            tmp_path.display(),
            path.display()
        )
    })?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickTask {
    pub id: String,
    pub label: String,
    pub command: String,
    pub source: String,
}

/// Discovers runnable quick tasks from `Cargo.toml`, `package.json`, `Makefile`, and `justfile`
/// in `root_dir` using bounded reads (<= 256 KiB per file).
pub fn discover_quick_tasks(root_dir: &Path) -> Vec<QuickTask> {
    let mut tasks = Vec::new();
    let mut seen_ids = HashSet::new();

    discover_cargo_tasks(root_dir, &mut tasks, &mut seen_ids);
    discover_package_json_tasks(root_dir, &mut tasks, &mut seen_ids);
    discover_makefile_tasks(root_dir, &mut tasks, &mut seen_ids);
    discover_justfile_tasks(root_dir, &mut tasks, &mut seen_ids);

    tasks
}

fn push_unique_task(
    tasks: &mut Vec<QuickTask>,
    seen_ids: &mut HashSet<String>,
    task: QuickTask,
) {
    if seen_ids.insert(task.id.clone()) {
        tasks.push(task);
    }
}

fn discover_cargo_tasks(
    root_dir: &Path,
    tasks: &mut Vec<QuickTask>,
    seen_ids: &mut HashSet<String>,
) {
    let cargo_path = root_dir.join("Cargo.toml");
    if read_bounded_utf8(&cargo_path, MAX_DISCOVERY_READ_BYTES).is_none() {
        return;
    }

    let defaults = [
        ("test", "Test Workspace", "cargo test --workspace"),
        (
            "clippy",
            "Clippy",
            "cargo clippy --workspace --all-targets",
        ),
        ("build-release", "Build Release", "cargo build --release"),
        ("run", "Run", "cargo run"),
    ];
    for (slug, label, cmd) in defaults {
        push_unique_task(
            tasks,
            seen_ids,
            QuickTask {
                id: format!("cargo:{slug}"),
                label: label.to_string(),
                command: cmd.to_string(),
                source: "Cargo".to_string(),
            },
        );
    }
}

fn discover_package_json_tasks(
    root_dir: &Path,
    tasks: &mut Vec<QuickTask>,
    seen_ids: &mut HashSet<String>,
) {
    let pkg_path = root_dir.join("package.json");
    let Some(raw) = read_bounded_utf8(&pkg_path, MAX_DISCOVERY_READ_BYTES) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    let Some(scripts) = val.get("scripts").and_then(|s| s.as_object()) else {
        return;
    };

    let mut names: Vec<&String> = scripts.keys().collect();
    names.sort();

    for script_name in names.into_iter().take(MAX_DISCOVERED_TASKS_PER_SOURCE) {
        if !is_safe_task_identifier(script_name) {
            continue;
        }
        push_unique_task(
            tasks,
            seen_ids,
            QuickTask {
                id: format!("npm:{script_name}"),
                label: script_name.clone(),
                command: format!("npm run {script_name}"),
                source: "package.json".to_string(),
            },
        );
    }
}

fn discover_makefile_tasks(
    root_dir: &Path,
    tasks: &mut Vec<QuickTask>,
    seen_ids: &mut HashSet<String>,
) {
    let candidates = ["Makefile", "makefile", "GNUmakefile"];
    let raw = candidates
        .iter()
        .find_map(|name| read_bounded_utf8(&root_dir.join(name), MAX_DISCOVERY_READ_BYTES));
    let Some(raw) = raw else {
        return;
    };

    let mut count = 0usize;
    for line in raw.lines() {
        if count >= MAX_DISCOVERED_TASKS_PER_SOURCE {
            break;
        }
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with('\t')
            || line.starts_with(' ')
            || line.starts_with('.')
        {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        // Skip Make variable assignments (`:=`, `::=`, `!=`).
        if rhs.starts_with('=') {
            continue;
        }
        let target = lhs.trim();
        if !is_valid_make_target(target) {
            continue;
        }
        push_unique_task(
            tasks,
            seen_ids,
            QuickTask {
                id: format!("make:{target}"),
                label: target.to_string(),
                command: format!("make {target}"),
                source: "Makefile".to_string(),
            },
        );
        count += 1;
    }
}

fn discover_justfile_tasks(
    root_dir: &Path,
    tasks: &mut Vec<QuickTask>,
    seen_ids: &mut HashSet<String>,
) {
    let candidates = ["justfile", "Justfile", ".justfile"];
    let raw = candidates
        .iter()
        .find_map(|name| read_bounded_utf8(&root_dir.join(name), MAX_DISCOVERY_READ_BYTES));
    let Some(raw) = raw else {
        return;
    };

    let mut count = 0usize;
    for line in raw.lines() {
        if count >= MAX_DISCOVERED_TASKS_PER_SOURCE {
            break;
        }
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(' ')
            || line.starts_with('\t')
            || line.starts_with('[')
        {
            continue;
        }
        let stripped = line.strip_prefix('@').unwrap_or(line);
        let Some((lhs, rhs)) = stripped.split_once(':') else {
            continue;
        };
        // Skip justfile variable assignments (`name := value`).
        if rhs.starts_with('=') {
            continue;
        }
        let Some(recipe) = lhs.split_whitespace().next() else {
            continue;
        };
        if matches!(recipe, "set" | "alias" | "export" | "import" | "mod") {
            continue;
        }
        if !is_valid_just_recipe(recipe) {
            continue;
        }
        push_unique_task(
            tasks,
            seen_ids,
            QuickTask {
                id: format!("just:{recipe}"),
                label: recipe.to_string(),
                command: format!("just {recipe}"),
                source: "Justfile".to_string(),
            },
        );
        count += 1;
    }
}

fn is_valid_make_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 64
        && !target.starts_with('-')
        && target
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_valid_just_recipe(recipe: &str) -> bool {
    let mut bytes = recipe.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    recipe.len() <= 64
        && (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_safe_task_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && !name.starts_with('-')
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.' | b'/')
        })
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TmuxSessionInfo {
    pub name: String,
    pub windows: u32,
    pub attached: bool,
    pub created: String,
}

/// Checks whether the `tmux` executable is available on PATH without invoking a shell.
pub fn is_tmux_available() -> bool {
    Command::new("tmux")
        .arg("-V")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Probes `tmux` availability and active sessions in a single process invocation.
/// Returns `(false, Ok(vec![]))` when `tmux` is not installed (`ErrorKind::NotFound`),
/// `(true, Ok(vec![]))` when `tmux` is installed but no tmux server is running,
/// or `(true, Ok(sessions))` / `(true, Err(message))`.
pub fn probe_tmux_sessions() -> (bool, Result<Vec<TmuxSessionInfo>, String>) {
    let mut child = match Command::new("tmux")
        .args([
            "list-sessions",
            "-F",
            "#{session_name}\t#{session_windows}\t#{session_attached}\t#{session_created_string}",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (false, Ok(Vec::new())),
        Err(err) => return (true, Err(format!("failed to execute tmux: {err}"))),
    };

    let mut stdout_buf = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let _ = stdout
            .take(MAX_TMUX_OUTPUT_BYTES)
            .read_to_end(&mut stdout_buf);
    }

    let mut stderr_buf = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr
            .take(MAX_TMUX_OUTPUT_BYTES)
            .read_to_end(&mut stderr_buf);
    }

    let status = match child.wait() {
        Ok(status) => status,
        Err(err) => return (true, Err(format!("failed waiting for tmux: {err}"))),
    };

    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr_buf);
        let lower = stderr_text.to_ascii_lowercase();
        if lower.contains("no server running")
            || lower.contains("no sessions")
            || lower.contains("error connecting")
            || lower.contains("no such file or directory")
        {
            return (true, Ok(Vec::new()));
        }
        let msg = stderr_text.trim();
        return (
            true,
            Err(if msg.is_empty() {
                format!("tmux list-sessions exited with status {status}")
            } else {
                msg.to_string()
            }),
        );
    }

    let stdout_text = String::from_utf8_lossy(&stdout_buf);
    (true, Ok(parse_tmux_sessions_output(&stdout_text)))
}

/// Discovers active `tmux` sessions cleanly.
/// Returns `Ok(vec![])` when `tmux` is not installed or when no tmux server is running.
pub fn list_tmux_sessions() -> Result<Vec<TmuxSessionInfo>, String> {
    probe_tmux_sessions().1
}

fn parse_tmux_sessions_output(stdout: &str) -> Vec<TmuxSessionInfo> {
    let mut sessions = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(4, '\t');
        let Some(name) = parts.next().map(str::trim) else {
            continue;
        };
        if !is_valid_tmux_session_name(name) {
            continue;
        }
        let windows = parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1);
        let attached = parts
            .next()
            .map(|s| {
                let t = s.trim();
                !t.is_empty() && t != "0"
            })
            .unwrap_or(false);
        let created = parts.next().map(|s| s.trim().to_string()).unwrap_or_default();

        sessions.push(TmuxSessionInfo {
            name: name.to_string(),
            windows,
            attached,
            created,
        });
    }
    sessions
}

fn is_valid_tmux_session_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TMUX_SESSION_NAME_LEN
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Validates `session_name` strictly (`[A-Za-z0-9_.-]+`, never leading `-`) and returns a safe
/// exact-match `tmux attach-session -t '=<name>'` command string.
pub fn build_tmux_attach_command(session_name: &str) -> Result<String, String> {
    let trimmed = session_name.trim();
    if !is_valid_tmux_session_name(trimmed) {
        return Err(format!(
            "invalid tmux session name '{session_name}': must match [A-Za-z0-9_.-]+ and not start with '-'"
        ));
    }
    Ok(format!("tmux attach-session -t '={trimmed}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_layouts_cover_expected_presets_and_capture_panes() {
        let builtins = builtin_workspace_layouts();
        assert_eq!(builtins.len(), 4);
        let names: Vec<&str> = builtins.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Full-Stack Dev",
                "Agent + Review",
                "Code + Terminal",
                "Tri-Pane Focus",
            ]
        );
        assert!(builtins.iter().all(|l| l.builtin));
        assert_eq!(builtins[0].root.pane_count(), 3);
        assert_eq!(builtins[1].root.pane_count(), 3);
        assert_eq!(builtins[2].root.pane_count(), 2);
        assert_eq!(builtins[3].root.pane_count(), 3);

        let dir = PathBuf::from("/tmp/demo");
        let captured = capture_layout_from_panes(
            "My Review Stack",
            &[
                PaneDescriptor::code_editor(dir.clone(), None, None),
                PaneDescriptor::diff_view(dir.clone()),
                PaneDescriptor::terminal(dir),
            ],
        );
        assert!(!captured.builtin);
        assert_eq!(captured.name, "My Review Stack");
        assert!(captured.id.starts_with("custom-my-review-stack-"));
        assert_eq!(captured.root.pane_count(), 3);
        assert!(captured.description.contains("Code Editor"));
        assert!(captured.description.contains("Git Diff"));
        assert!(captured.description.contains("Terminal"));
    }

    #[test]
    fn custom_layouts_save_and_load_atomic_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Initially only built-in layouts are loaded.
        let initial = load_saved_layouts(dir.path());
        assert_eq!(initial.len(), 4);

        let custom = SavedWorkspaceLayout {
            id: "custom-api-lab".to_string(),
            name: "API Lab".to_string(),
            description: "2 panes: API Client · Terminal".to_string(),
            builtin: false,
            root: LayoutNodeTemplate::split(
                true,
                0.99, // intentionally out of bounds to verify sanitization
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::ApiClient),
                LayoutNodeTemplate::leaf(LayoutPaneTemplate::Terminal),
            ),
        };

        let mut to_save = builtin_workspace_layouts();
        to_save.push(custom.clone());

        save_custom_layouts(dir.path(), &to_save).expect("save custom layouts");
        assert!(layouts_storage_path(dir.path()).is_file());

        // Builtins must not be persisted into layouts.json
        let raw = fs::read_to_string(layouts_storage_path(dir.path())).expect("read layouts.json");
        let on_disk: Vec<SavedWorkspaceLayout> =
            serde_json::from_str(&raw).expect("parse layouts.json");
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].id, "custom-api-lab");

        // Loading merges built-ins + custom layout with sanitized split ratio
        let loaded = load_saved_layouts(dir.path());
        assert_eq!(loaded.len(), 5);
        let found = loaded
            .iter()
            .find(|l| l.id == "custom-api-lab")
            .expect("custom layout present");
        assert!(!found.builtin);
        assert_eq!(found.name, "API Lab");
        match &found.root {
            LayoutNodeTemplate::Split { ratio, .. } => {
                assert!((*ratio - MAX_SPLIT_RATIO).abs() < 1e-6);
            }
            LayoutNodeTemplate::Leaf(_) => panic!("expected split root"),
        }
    }

    #[test]
    fn discover_quick_tasks_parses_cargo_package_json_makefile_and_justfile() {
        let dir = tempfile::tempdir().expect("tempdir");

        fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .expect("write Cargo.toml");

        fs::write(
            dir.path().join("package.json"),
            r#"{
                "name": "demo-web",
                "scripts": {
                    "dev": "vite",
                    "build": "vite build",
                    "test:e2e": "playwright test",
                    "bad;rm -rf /": "nope",
                    "-dash": "nope"
                }
            }"#,
        )
        .expect("write package.json");

        fs::write(
            dir.path().join("Makefile"),
            r#"
.PHONY: build test
CC := clang
FLAGS = -O2

build:
	@echo building

test_unit: build
	@echo testing

deploy-staging:
	@echo deploying
"#,
        )
        .expect("write Makefile");

        fs::write(
            dir.path().join("justfile"),
            r#"
set shell := ["bash", "-cu"]
version := "1.0.0"

# Run lint checks
@lint:
    cargo clippy

fmt-check arg='all':
    cargo fmt --check
"#,
        )
        .expect("write justfile");

        let tasks = discover_quick_tasks(dir.path());

        assert!(tasks.iter().any(|t| t.source == "Cargo" && t.command == "cargo test --workspace"));
        assert!(
            tasks
                .iter()
                .any(|t| t.source == "Cargo" && t.command == "cargo clippy --workspace --all-targets")
        );
        assert!(tasks.iter().any(|t| t.source == "Cargo" && t.command == "cargo build --release"));
        assert!(tasks.iter().any(|t| t.source == "Cargo" && t.command == "cargo run"));

        assert!(tasks.iter().any(|t| t.source == "package.json" && t.command == "npm run dev"));
        assert!(tasks.iter().any(|t| t.source == "package.json" && t.command == "npm run build"));
        assert!(tasks.iter().any(|t| t.source == "package.json" && t.command == "npm run test:e2e"));
        assert!(!tasks.iter().any(|t| t.command.contains("rm -rf")));
        assert!(!tasks.iter().any(|t| t.command.contains("-dash")));

        assert!(tasks.iter().any(|t| t.source == "Makefile" && t.command == "make build"));
        assert!(tasks.iter().any(|t| t.source == "Makefile" && t.command == "make test_unit"));
        assert!(tasks.iter().any(|t| t.source == "Makefile" && t.command == "make deploy-staging"));
        assert!(!tasks.iter().any(|t| t.command == "make .PHONY"));
        assert!(!tasks.iter().any(|t| t.command == "make CC"));

        assert!(tasks.iter().any(|t| t.source == "Justfile" && t.command == "just lint"));
        assert!(tasks.iter().any(|t| t.source == "Justfile" && t.command == "just fmt-check"));
        assert!(!tasks.iter().any(|t| t.command == "just set"));
        assert!(!tasks.iter().any(|t| t.command == "just version"));
    }

    #[test]
    fn tmux_session_validation_and_parsing() {
        assert_eq!(
            build_tmux_attach_command("dev_main.01-work").expect("valid session"),
            "tmux attach-session -t '=dev_main.01-work'"
        );

        for invalid in [
            "",
            "-leading-dash",
            "foo;rm -rf /",
            "foo$(whoami)",
            "foo`id`",
            "foo bar",
            "foo'bar",
            "foo\"bar",
            "foo|cat",
            "foo\nbar",
        ] {
            assert!(
                build_tmux_attach_command(invalid).is_err(),
                "expected invalid session name to be rejected: {invalid:?}"
            );
        }

        let sample = "main\t3\t1\tMon Dec 8 10:00:00 2026\n\
                      bg-worker.1\t2\t0\tMon Dec 8 11:15:00 2026\n\
                      bad;inject\t1\t0\tMon Dec 8 11:20:00 2026\n";
        let parsed = parse_tmux_sessions_output(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "main");
        assert_eq!(parsed[0].windows, 3);
        assert!(parsed[0].attached);
        assert_eq!(parsed[0].created, "Mon Dec 8 10:00:00 2026");

        assert_eq!(parsed[1].name, "bg-worker.1");
        assert_eq!(parsed[1].windows, 2);
        assert!(!parsed[1].attached);
    }
}
