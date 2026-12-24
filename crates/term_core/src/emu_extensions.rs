//! Bundled "emu-*" extension pack for the Emu harness (stock `pi` v1.8+ primary runtime,
//! `omp` fallback).
//!
//! The TypeScript sources live in `extensions/emu/` and ship inside `TermEmu.app`
//! (`Contents/Resources/emu-extensions`). They are loaded per session with `-e <file>`, so
//! `~/.pi` and `~/.omp` are never modified. This module is 100% GPUI-free so resolution and
//! enablement stay headlessly testable.

use std::path::{Path, PathBuf};

/// Env override for the extension directory (used by tests and developer builds).
pub const EMU_EXTENSIONS_DIR_ENV: &str = "TERMEMU_EXTENSIONS_DIR";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmuExtensionSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub file: &'static str,
    /// Model-visible tools or slash commands the extension adds.
    pub provides: &'static str,
    /// Needs the host to render dialogs (pi extension UI), so `--no-ui` must be omitted.
    pub needs_ui: bool,
    /// Loaded on stock `pi` only; skipped when falling back to `omp` (which ships built-ins with
    /// the same tool names like `todo`, `task`, `wait`).
    pub stock_pi_only: bool,
}

pub const EMU_EXTENSIONS: &[EmuExtensionSpec] = &[
    EmuExtensionSpec {
        id: "emu-core",
        name: "Emu Core",
        description: "Identifies the Emu harness to the model and TermEmu; adds the /emu command.",
        file: "emu-core.ts",
        provides: "/emu",
        needs_ui: false,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-todo",
        name: "Phased Todos",
        description: "Branch-safe phased task checklists synced live to TermEmu's Plan widget.",
        file: "emu-todo.ts",
        provides: "todo tool, /todos",
        needs_ui: false,
        stock_pi_only: true,
    },
    EmuExtensionSpec {
        id: "emu-subagents",
        name: "Subagents & A2A",
        description: "Spawns parallel child pi subagents with unified wait, A2A messages, and mid-run steering.",
        file: "emu-subagents.ts",
        provides: "task, wait, steer_subagent, agent_message",
        needs_ui: false,
        stock_pi_only: true,
    },
    EmuExtensionSpec {
        id: "emu-background",
        name: "Background Shell Jobs",
        description: "Runs detached shell commands with bounded logs, process-group cleanup, and worker cards.",
        file: "emu-background.ts",
        provides: "bg_run, bg_status, bg_logs, bg_kill, /bg",
        needs_ui: false,
        stock_pi_only: true,
    },
    EmuExtensionSpec {
        id: "emu-app",
        name: "TermEmu Surfaces",
        description: "Lets Emu read and change Kanban, Inbox, Notes, Whiteboard, Design, Browser and Editor.",
        file: "emu-app.ts",
        provides: "termemu tool",
        needs_ui: false,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-browser",
        name: "Meridian Browser Control",
        description: "First-class automation for TermEmu's built-in Meridian Browser: semantic snapshots (@refs), click/fill/press/select/scroll, JS eval, screenshots, waits, and batch rounds.",
        file: "emu-browser.ts",
        provides: "browser tool, /browser",
        needs_ui: false,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-artifacts",
        name: "Inline Artifacts",
        description: "Creates versioned HTML, SVG, Markdown, Mermaid, and code artifacts rendered inline.",
        file: "emu-artifacts.ts",
        provides: "artifact tool, /artifacts",
        needs_ui: false,
        stock_pi_only: true,
    },
    EmuExtensionSpec {
        id: "emu-ask",
        name: "Ask User",
        description: "Structured multiple-choice and free-text questions rendered as native cards.",
        file: "emu-ask.ts",
        provides: "emu_ask_user tool",
        needs_ui: true,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-permissions",
        name: "Permission Policy",
        description: "Denies destructive commands and asks before risky ones (force push, sudo, writes outside the workspace).",
        file: "emu-permissions.ts",
        provides: "tool_call gate, /emu-policy",
        needs_ui: true,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-memory",
        name: "Workspace Memory",
        description: "Durable per-workspace notes in .term-emu/memory, indexed into the system prompt.",
        file: "emu-memory.ts",
        provides: "memory_save, memory_search tools",
        needs_ui: false,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-workflows",
        name: "Dynamic Workflows",
        description: "Reusable multi-step Markdown workflows in .term-emu/workflows with {{variable}} substitution.",
        file: "emu-workflows.ts",
        provides: "workflow_list, workflow_run, workflow_save, /workflow",
        needs_ui: false,
        stock_pi_only: false,
    },
    EmuExtensionSpec {
        id: "emu-btw",
        name: "Side Questions (/btw)",
        description: "Answers quick parallel side questions without interrupting or mutating the active turn.",
        file: "emu-btw.ts",
        provides: "btw tool, /ask, /btw",
        needs_ui: false,
        stock_pi_only: true,
    },
    EmuExtensionSpec {
        id: "emu-goal",
        name: "Durable Goals",
        description: "Keep a goal and its verification criteria in the current chat. Continue unfinished work within the reminder limit.",
        file: "emu-goal.ts",
        provides: "goal_set, goal_update, goal_status, /build, /goal",
        needs_ui: false,
        stock_pi_only: true,
    },
    EmuExtensionSpec {
        id: "emu-mcp",
        name: "MCP Config Bridge",
        description: "Auto-bridges ~/.omp/agent/mcp.json and project .mcp.json into stock pi's native MCP runtime.",
        file: "emu-mcp.ts",
        provides: "MCP server bridge",
        needs_ui: false,
        stock_pi_only: true,
    },
];

pub fn emu_extension_spec(id: &str) -> Option<&'static EmuExtensionSpec> {
    EMU_EXTENSIONS.iter().find(|spec| spec.id == id)
}

pub fn is_emu_extension_enabled(id: &str, disabled: &[String]) -> bool {
    !disabled.iter().any(|d| d.trim() == id)
}

/// Returns `true` for extension paths originating from an `omp` installation (e.g.
/// `~/.omp/agent/extensions/omp-artifacts/artifacts.ts`), which rely on OMP-only APIs like
/// `pi.zod` and must NOT be passed to stock `pi`.
pub fn is_omp_only_extension_path(raw: &str) -> bool {
    let lower = raw.trim().replace('\\', "/").to_ascii_lowercase();
    lower.contains("/.omp/")
        || lower.starts_with(".omp/")
        || lower.starts_with("~/.omp/")
        || lower.contains("/omp-artifacts/")
}

fn is_valid_extension_dir(dir: &Path) -> bool {
    dir.join("emu-core.ts").is_file()
}

/// Pure resolver: env override, then the app bundle resources next to the executable, then the
/// in-repo development copy.
pub fn resolve_emu_extensions_dir_with(
    env_dir: Option<&str>,
    exe: Option<&Path>,
    dev_dir: &Path,
) -> Option<PathBuf> {
    if let Some(raw) = env_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let dir = PathBuf::from(raw);
        if is_valid_extension_dir(&dir) {
            return Some(dir);
        }
    }
    if let Some(exe) = exe
        && let Some(macos_dir) = exe.parent()
    {
        let bundled = macos_dir.join("..").join("Resources").join("emu-extensions");
        if is_valid_extension_dir(&bundled) {
            return Some(bundled);
        }
    }
    is_valid_extension_dir(dev_dir).then(|| dev_dir.to_path_buf())
}

pub fn resolve_emu_extensions_dir() -> Option<PathBuf> {
    let env_dir = std::env::var(EMU_EXTENSIONS_DIR_ENV).ok();
    let exe = std::env::current_exe().ok();
    let dev_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("extensions")
        .join("emu");
    resolve_emu_extensions_dir_with(env_dir.as_deref(), exe.as_deref(), &dev_dir)
}

/// Absolute paths of enabled extensions applicable to `is_omp` whose files exist in `dir`,
/// in registry order.
pub fn enabled_emu_extension_paths_for_runtime(
    dir: &Path,
    disabled: &[String],
    is_omp: bool,
) -> Vec<PathBuf> {
    EMU_EXTENSIONS
        .iter()
        .filter(|spec| !(is_omp && spec.stock_pi_only))
        .filter(|spec| is_emu_extension_enabled(spec.id, disabled))
        .map(|spec| dir.join(spec.file))
        .filter(|path| path.is_file())
        .collect()
}

/// Absolute paths of enabled stock-`pi` extensions whose files exist in `dir`, in registry order.
pub fn enabled_emu_extension_paths(dir: &Path, disabled: &[String]) -> Vec<PathBuf> {
    enabled_emu_extension_paths_for_runtime(dir, disabled, false)
}

/// Whether any enabled extension needs host-rendered dialogs.
pub fn emu_extensions_need_ui(disabled: &[String]) -> bool {
    EMU_EXTENSIONS
        .iter()
        .any(|spec| spec.needs_ui && is_emu_extension_enabled(spec.id, disabled))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn seed_dir(dir: &Path) {
        fs::create_dir_all(dir).expect("mkdir");
        for spec in EMU_EXTENSIONS {
            fs::write(dir.join(spec.file), "export default function () {}\n").expect("write");
        }
    }

    #[test]
    fn registry_ids_and_files_are_unique_and_typescript() {
        let mut ids: Vec<_> = EMU_EXTENSIONS.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), EMU_EXTENSIONS.len());
        assert_eq!(EMU_EXTENSIONS.len(), 14);
        assert_eq!(emu_extension_spec("emu-browser").map(|s| s.file), Some("emu-browser.ts"));
        assert!(is_omp_only_extension_path(
            "/Users/test/.omp/agent/extensions/omp-artifacts/artifacts.ts"
        ));
        assert!(is_omp_only_extension_path("~/.omp/agent/extensions/foo.ts"));
        assert!(!is_omp_only_extension_path("/Users/test/.pi/agent/extensions/custom.ts"));
        assert!(!is_omp_only_extension_path("./custom-user-ext.ts"));
        assert!(EMU_EXTENSIONS.iter().all(|s| s.file.ends_with(".ts") && s.file.starts_with("emu-")));
        assert_eq!(emu_extension_spec("emu-subagents").map(|s| s.file), Some("emu-subagents.ts"));
        assert!(emu_extension_spec("nope").is_none());
    }

    #[test]
    fn resolver_prefers_env_then_bundle_then_dev() {
        let root = tempdir().expect("tmp");
        let env_dir = root.path().join("env");
        let bundle = root.path().join("App.app/Contents");
        let dev = root.path().join("dev");
        seed_dir(&env_dir);
        seed_dir(&bundle.join("Resources/emu-extensions"));
        seed_dir(&dev);
        let exe = bundle.join("MacOS/term-emu");
        fs::create_dir_all(exe.parent().expect("parent")).expect("mkdir");

        let env_str = env_dir.to_string_lossy().to_string();
        assert_eq!(
            resolve_emu_extensions_dir_with(Some(&env_str), Some(&exe), &dev),
            Some(env_dir.clone())
        );
        let from_bundle = resolve_emu_extensions_dir_with(None, Some(&exe), &dev).expect("bundle");
        assert!(from_bundle.ends_with("Resources/emu-extensions"));
        assert_eq!(resolve_emu_extensions_dir_with(Some("/nope"), None, &dev), Some(dev.clone()));
        assert_eq!(resolve_emu_extensions_dir_with(None, None, &root.path().join("missing")), None);
    }

    #[test]
    fn enabled_paths_respect_runtime_disabled_ids_and_missing_files() {
        let root = tempdir().expect("tmp");
        seed_dir(root.path());
        let all_pi = enabled_emu_extension_paths(root.path(), &[]);
        assert_eq!(all_pi.len(), EMU_EXTENSIONS.len());
        assert!(all_pi[0].ends_with("emu-core.ts"));
        assert!(all_pi.iter().any(|p| p.ends_with("emu-subagents.ts")));

        // omp fallback skips stock_pi_only extensions to avoid colliding with omp built-ins.
        let omp_paths = enabled_emu_extension_paths_for_runtime(root.path(), &[], true);
        let expected_omp = EMU_EXTENSIONS.iter().filter(|s| !s.stock_pi_only).count();
        assert_eq!(omp_paths.len(), expected_omp);
        assert!(omp_paths.iter().all(|p| !p.ends_with("emu-subagents.ts")));

        let some = enabled_emu_extension_paths(
            root.path(),
            &["emu-memory".to_string(), " emu-ask ".to_string()],
        );
        assert!(some.iter().all(|p| !p.ends_with("emu-memory.ts") && !p.ends_with("emu-ask.ts")));
        assert_eq!(some.len(), EMU_EXTENSIONS.len() - 2);

        fs::remove_file(root.path().join("emu-app.ts")).expect("rm");
        assert!(enabled_emu_extension_paths(root.path(), &[]).iter().all(|p| !p.ends_with("emu-app.ts")));
    }

    #[test]
    fn ui_requirement_tracks_enabled_extensions() {
        assert!(emu_extensions_need_ui(&[]));
        let ui_ids: Vec<String> = EMU_EXTENSIONS
            .iter()
            .filter(|s| s.needs_ui)
            .map(|s| s.id.to_string())
            .collect();
        assert!(!emu_extensions_need_ui(&ui_ids));
    }
}
