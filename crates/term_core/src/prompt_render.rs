use crate::persistence::{
    PromptClockStyle, PromptColorScheme, PromptDirectoryStyle, PromptFill, PromptFrame,
    PromptGitStyle, PromptPreset, PromptSegment, PromptSeparator, TerminalPromptSettings,
};
use crate::workspace::detect_git_context;
use anyhow::{Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_PROMPT_CONFIG_BYTES: u64 = 64 * 1024;
const LEADER_DOT_RGB: Rgb = Rgb(74, 78, 90);
const ERROR_CORAL_RGB: Rgb = Rgb(248, 113, 113);
const OS_TEXT_RGB: Rgb = Rgb(226, 232, 240);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rgb(u8, u8, u8);

#[derive(Debug, Clone, Copy)]
struct AnsiPalette {
    dir_bg: Rgb,
    dir_fg: Rgb,
    dir_text: Rgb,
    git_bg: Rgb,
    git_fg: Rgb,
    git_text: Rgb,
    dur_bg: Rgb,
    dur_fg: Rgb,
    dur_text: Rgb,
    meta_bg: Rgb,
    meta_fg: Rgb,
    meta_text: Rgb,
    accent: Rgb,
    muted: Rgb,
    error: Rgb,
}

fn ansi_palette(scheme: PromptColorScheme) -> AnsiPalette {
    match scheme {
        PromptColorScheme::Tern => AnsiPalette {
            dir_bg: Rgb(0x25, 0x63, 0xEB),
            dir_fg: Rgb(0xF8, 0xFA, 0xFC),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0x16, 0xA3, 0x4A),
            git_fg: Rgb(0x05, 0x2E, 0x16),
            git_text: Rgb(0x4A, 0xDE, 0x80),
            dur_bg: Rgb(0xD9, 0x77, 0x06),
            dur_fg: Rgb(0x1C, 0x19, 0x17),
            dur_text: Rgb(0xFB, 0xBF, 0x24),
            meta_bg: Rgb(0x33, 0x41, 0x55),
            meta_fg: Rgb(0xCB, 0xD5, 0xE1),
            meta_text: Rgb(0xCB, 0xD5, 0xE1),
            accent: Rgb(0x38, 0xBD, 0xF8),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Classic => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x60, 0xA5, 0xFA),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0x1F, 0x29, 0x37),
            git_fg: Rgb(0x4A, 0xDE, 0x80),
            git_text: Rgb(0x4A, 0xDE, 0x80),
            dur_bg: Rgb(0x1F, 0x29, 0x37),
            dur_fg: Rgb(0xFB, 0xBF, 0x24),
            dur_text: Rgb(0xFB, 0xBF, 0x24),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x94, 0xA3, 0xB8),
            meta_text: Rgb(0x94, 0xA3, 0xB8),
            accent: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Rainbow => AnsiPalette {
            dir_bg: Rgb(0x02, 0x84, 0xC7),
            dir_fg: Rgb(0xFF, 0xFF, 0xFF),
            dir_text: Rgb(0x38, 0xBD, 0xF8),
            git_bg: Rgb(0x65, 0xA3, 0x0D),
            git_fg: Rgb(0x0F, 0x17, 0x2A),
            git_text: Rgb(0xA3, 0xE6, 0x35),
            dur_bg: Rgb(0xEA, 0x58, 0x0C),
            dur_fg: Rgb(0xFF, 0xFF, 0xFF),
            dur_text: Rgb(0xFB, 0x92, 0x3C),
            meta_bg: Rgb(0x7C, 0x3A, 0xED),
            meta_fg: Rgb(0xF5, 0xF3, 0xFF),
            meta_text: Rgb(0xC4, 0xB5, 0xFD),
            accent: Rgb(0x22, 0xC5, 0x5E),
            muted: Rgb(0x94, 0xA3, 0xB8),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Lean => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x38, 0xBD, 0xF8),
            dir_text: Rgb(0x38, 0xBD, 0xF8),
            git_bg: Rgb(0x1E, 0x29, 0x3B),
            git_fg: Rgb(0x94, 0xA3, 0xB8),
            git_text: Rgb(0x94, 0xA3, 0xB8),
            dur_bg: Rgb(0x1E, 0x29, 0x3B),
            dur_fg: Rgb(0xEA, 0xB3, 0x08),
            dur_text: Rgb(0xEA, 0xB3, 0x08),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x64, 0x74, 0x8B),
            meta_text: Rgb(0x94, 0xA3, 0xB8),
            accent: Rgb(0xA8, 0x55, 0xF7),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Pure => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x3B, 0x82, 0xF6),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0x1E, 0x29, 0x3B),
            git_fg: Rgb(0x6B, 0x72, 0x80),
            git_text: Rgb(0x9C, 0xA3, 0xAF),
            dur_bg: Rgb(0x1E, 0x29, 0x3B),
            dur_fg: Rgb(0xF5, 0x9E, 0x0B),
            dur_text: Rgb(0xF5, 0x9E, 0x0B),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x9C, 0xA3, 0xAF),
            meta_text: Rgb(0x9C, 0xA3, 0xAF),
            accent: Rgb(0xEC, 0x48, 0x99),
            muted: Rgb(0x6B, 0x72, 0x80),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Starship => AnsiPalette {
            dir_bg: Rgb(0x1E, 0x29, 0x3B),
            dir_fg: Rgb(0x22, 0xD3, 0xEE),
            dir_text: Rgb(0x22, 0xD3, 0xEE),
            git_bg: Rgb(0x1E, 0x29, 0x3B),
            git_fg: Rgb(0xC0, 0x84, 0xFC),
            git_text: Rgb(0xC0, 0x84, 0xFC),
            dur_bg: Rgb(0x1E, 0x29, 0x3B),
            dur_fg: Rgb(0xFA, 0xCC, 0x15),
            dur_text: Rgb(0xFA, 0xCC, 0x15),
            meta_bg: Rgb(0x1E, 0x29, 0x3B),
            meta_fg: Rgb(0x4A, 0xDE, 0x80),
            meta_text: Rgb(0x4A, 0xDE, 0x80),
            accent: Rgb(0x4A, 0xDE, 0x80),
            muted: Rgb(0x64, 0x74, 0x8B),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Agnoster => AnsiPalette {
            dir_bg: Rgb(0x1D, 0x4E, 0xD8),
            dir_fg: Rgb(0xF8, 0xFA, 0xFC),
            dir_text: Rgb(0x60, 0xA5, 0xFA),
            git_bg: Rgb(0xEA, 0xB3, 0x08),
            git_fg: Rgb(0x0F, 0x17, 0x2A),
            git_text: Rgb(0xFA, 0xCC, 0x15),
            dur_bg: Rgb(0x47, 0x55, 0x69),
            dur_fg: Rgb(0xF8, 0xFA, 0xFC),
            dur_text: Rgb(0xCB, 0xD5, 0xE1),
            meta_bg: Rgb(0x33, 0x41, 0x55),
            meta_fg: Rgb(0xE2, 0xE8, 0xF0),
            meta_text: Rgb(0xE2, 0xE8, 0xF0),
            accent: Rgb(0xF8, 0xFA, 0xFC),
            muted: Rgb(0x94, 0xA3, 0xB8),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Catppuccin => AnsiPalette {
            dir_bg: Rgb(0xF3, 0x8B, 0xA8),
            dir_fg: Rgb(0x11, 0x11, 0x1B),
            dir_text: Rgb(0xF3, 0x8B, 0xA8),
            git_bg: Rgb(0xFA, 0xB3, 0x87),
            git_fg: Rgb(0x11, 0x11, 0x1B),
            git_text: Rgb(0xFA, 0xB3, 0x87),
            dur_bg: Rgb(0xA6, 0xE3, 0xA1),
            dur_fg: Rgb(0x11, 0x11, 0x1B),
            dur_text: Rgb(0xA6, 0xE3, 0xA1),
            meta_bg: Rgb(0x89, 0xB4, 0xFA),
            meta_fg: Rgb(0x11, 0x11, 0x1B),
            meta_text: Rgb(0x89, 0xB4, 0xFA),
            accent: Rgb(0xCB, 0xA6, 0xF7),
            muted: Rgb(0x7F, 0x84, 0x9C),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::Gruvbox => AnsiPalette {
            dir_bg: Rgb(0xD6, 0x5D, 0x0E),
            dir_fg: Rgb(0xFB, 0xF1, 0xC7),
            dir_text: Rgb(0xFE, 0x80, 0x19),
            git_bg: Rgb(0xD7, 0x99, 0x21),
            git_fg: Rgb(0x28, 0x28, 0x28),
            git_text: Rgb(0xFA, 0xBD, 0x2F),
            dur_bg: Rgb(0x68, 0x9D, 0x6A),
            dur_fg: Rgb(0xFB, 0xF1, 0xC7),
            dur_text: Rgb(0x8E, 0xC0, 0x7C),
            meta_bg: Rgb(0x45, 0x85, 0x88),
            meta_fg: Rgb(0xFB, 0xF1, 0xC7),
            meta_text: Rgb(0x83, 0xA5, 0x98),
            accent: Rgb(0xB8, 0xBB, 0x26),
            muted: Rgb(0x92, 0x83, 0x74),
            error: Rgb(0xFB, 0x49, 0x34),
        },
        PromptColorScheme::Pastel => AnsiPalette {
            dir_bg: Rgb(0x93, 0xC5, 0xFD),
            dir_fg: Rgb(0x0F, 0x17, 0x2A),
            dir_text: Rgb(0x93, 0xC5, 0xFD),
            git_bg: Rgb(0xFB, 0xCF, 0xE8),
            git_fg: Rgb(0x0F, 0x17, 0x2A),
            git_text: Rgb(0xFB, 0xCF, 0xE8),
            dur_bg: Rgb(0xFD, 0xE6, 0x8A),
            dur_fg: Rgb(0x0F, 0x17, 0x2A),
            dur_text: Rgb(0xFD, 0xE6, 0x8A),
            meta_bg: Rgb(0xC4, 0xB5, 0xFD),
            meta_fg: Rgb(0x0F, 0x17, 0x2A),
            meta_text: Rgb(0xC4, 0xB5, 0xFD),
            accent: Rgb(0xA7, 0xF3, 0xD0),
            muted: Rgb(0x94, 0xA3, 0xB8),
            error: ERROR_CORAL_RGB,
        },
        PromptColorScheme::TokyoNight => AnsiPalette {
            dir_bg: Rgb(0x3D, 0x59, 0xA1),
            dir_fg: Rgb(0xC0, 0xCA, 0xF5),
            dir_text: Rgb(0x7A, 0xA2, 0xF7),
            git_bg: Rgb(0x2A, 0xC3, 0xDE),
            git_fg: Rgb(0x15, 0x16, 0x1E),
            git_text: Rgb(0x2A, 0xC3, 0xDE),
            dur_bg: Rgb(0xBB, 0x9A, 0xF7),
            dur_fg: Rgb(0x15, 0x16, 0x1E),
            dur_text: Rgb(0xBB, 0x9A, 0xF7),
            meta_bg: Rgb(0x24, 0x28, 0x3B),
            meta_fg: Rgb(0x7A, 0xA2, 0xF7),
            meta_text: Rgb(0x9A, 0xA5, 0xCE),
            accent: Rgb(0x7D, 0xCF, 0xFF),
            muted: Rgb(0x56, 0x5F, 0x89),
            error: Rgb(0xF7, 0x76, 0x8E),
        },
        PromptColorScheme::Nord => AnsiPalette {
            dir_bg: Rgb(0x5E, 0x81, 0xAC),
            dir_fg: Rgb(0xEC, 0xEF, 0xF4),
            dir_text: Rgb(0x81, 0xA1, 0xC1),
            git_bg: Rgb(0x88, 0xC0, 0xD0),
            git_fg: Rgb(0x2E, 0x34, 0x40),
            git_text: Rgb(0x88, 0xC0, 0xD0),
            dur_bg: Rgb(0xA3, 0xBE, 0x8C),
            dur_fg: Rgb(0x2E, 0x34, 0x40),
            dur_text: Rgb(0xA3, 0xBE, 0x8C),
            meta_bg: Rgb(0x43, 0x4C, 0x5E),
            meta_fg: Rgb(0xD8, 0xDE, 0xE9),
            meta_text: Rgb(0xD8, 0xDE, 0xE9),
            accent: Rgb(0x88, 0xC0, 0xD0),
            muted: Rgb(0x61, 0x6E, 0x88),
            error: Rgb(0xBF, 0x61, 0x6A),
        },
        PromptColorScheme::Dracula => AnsiPalette {
            dir_bg: Rgb(0xBD, 0x93, 0xF9),
            dir_fg: Rgb(0x28, 0x2A, 0x36),
            dir_text: Rgb(0xBD, 0x93, 0xF9),
            git_bg: Rgb(0xFF, 0x79, 0xC6),
            git_fg: Rgb(0x28, 0x2A, 0x36),
            git_text: Rgb(0xFF, 0x79, 0xC6),
            dur_bg: Rgb(0x50, 0xFA, 0x7B),
            dur_fg: Rgb(0x28, 0x2A, 0x36),
            dur_text: Rgb(0x50, 0xFA, 0x7B),
            meta_bg: Rgb(0x44, 0x47, 0x5A),
            meta_fg: Rgb(0xF8, 0xF8, 0xF2),
            meta_text: Rgb(0xF8, 0xF8, 0xF2),
            accent: Rgb(0x50, 0xFA, 0x7B),
            muted: Rgb(0x62, 0x72, 0xA4),
            error: Rgb(0xFF, 0x55, 0x55),
        },
        PromptColorScheme::Monochrome => AnsiPalette {
            dir_bg: Rgb(0x3F, 0x3F, 0x46),
            dir_fg: Rgb(0xFA, 0xFA, 0xFA),
            dir_text: Rgb(0xF4, 0xF4, 0xF5),
            git_bg: Rgb(0x27, 0x27, 0x2A),
            git_fg: Rgb(0xD4, 0xD4, 0xD8),
            git_text: Rgb(0xD4, 0xD4, 0xD8),
            dur_bg: Rgb(0x27, 0x27, 0x2A),
            dur_fg: Rgb(0xA1, 0xA1, 0xAA),
            dur_text: Rgb(0xA1, 0xA1, 0xAA),
            meta_bg: Rgb(0x18, 0x18, 0x1B),
            meta_fg: Rgb(0xA1, 0xA1, 0xAA),
            meta_text: Rgb(0xA1, 0xA1, 0xAA),
            accent: Rgb(0xE4, 0xE4, 0xE7),
            muted: Rgb(0x71, 0x71, 0x7A),
            error: ERROR_CORAL_RGB,
        },
    }
}

/// Canonical path to the persisted native prompt JSON config read by `--render-prompt`.
pub fn native_prompt_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("term-emu").join("native-prompt.json"))
}

/// Atomically writes `TerminalPromptSettings` JSON to `native_prompt_config_path()`.
pub fn write_native_prompt_config(prompt: &TerminalPromptSettings) -> Result<()> {
    let Some(path) = native_prompt_config_path() else {
        return Ok(());
    };
    write_native_prompt_config_to(&path, prompt)
}

fn write_native_prompt_config_to(path: &Path, prompt: &TerminalPromptSettings) -> Result<()> {
    let content = serde_json::to_string_pretty(prompt)
        .context("failed to serialize native prompt config")?;
    if let Ok(existing) = std::fs::read_to_string(path)
        && existing == content
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("native-prompt.json"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, &content)
        .with_context(|| format!("failed to write temp prompt config {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed to rename {} -> {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    Ok(())
}

/// Reads `TerminalPromptSettings` from `TERM_EMU_PROMPT_CONFIG` or `native_prompt_config_path()`,
/// bounded to `<= 64 KiB`, falling back to `TerminalPromptSettings::default()`.
pub fn read_native_prompt_config() -> TerminalPromptSettings {
    let path = std::env::var_os("TERM_EMU_PROMPT_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(native_prompt_config_path);
    match path {
        Some(p) => read_native_prompt_config_from(&p),
        None => TerminalPromptSettings::default(),
    }
}

fn read_native_prompt_config_from(path: &Path) -> TerminalPromptSettings {
    let Ok(file) = std::fs::File::open(path) else {
        return TerminalPromptSettings::default();
    };
    let mut buf = Vec::new();
    if file
        .take(MAX_PROMPT_CONFIG_BYTES + 1)
        .read_to_end(&mut buf)
        .is_err()
    {
        return TerminalPromptSettings::default();
    }
    if buf.len() as u64 > MAX_PROMPT_CONFIG_BYTES {
        return TerminalPromptSettings::default();
    }
    match serde_json::from_slice::<TerminalPromptSettings>(&buf) {
        Ok(mut settings) => {
            settings.sanitize();
            settings
        }
        Err(_) => TerminalPromptSettings::default(),
    }
}

/// Determines whether the built-in native inline prompt should render for the active shell.
///
/// - Disabled when `!prompt.enabled`.
/// - When `prompt.preset == PromptPreset::P10kConfig`, defers to Powerlevel10k ONLY if
///   `~/.p10k.zsh` actually exists; otherwise activates the native prompt so shells never
///   regress to macOS's default `user@host dir %`.
/// - Active for all other presets.
pub fn should_use_native_prompt(prompt: &TerminalPromptSettings, home_dir: Option<&Path>) -> bool {
    if !prompt.enabled {
        return false;
    }
    if prompt.preset == PromptPreset::P10kConfig {
        return !home_dir.is_some_and(|h| h.join(".p10k.zsh").is_file());
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptRenderContext {
    pub cwd: PathBuf,
    pub home_dir: Option<PathBuf>,
    pub repo_root: Option<PathBuf>,
    pub cols: usize,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub shell: String,
    pub host: String,
    pub user: String,
    pub git_branch: Option<String>,
    pub git_ahead: usize,
    pub git_modified: usize,
    pub git_untracked: usize,
    pub aws_profile: Option<String>,
    pub aws_region: Option<String>,
    pub gcloud_context: Option<String>,
    pub python_venv: Option<String>,
    pub node_version: Option<String>,
    pub rust_version: Option<String>,
    pub clock_hms: (u32, u32, u32),
}

impl Default for PromptRenderContext {
    fn default() -> Self {
        Self {
            cwd: PathBuf::from("."),
            home_dir: None,
            repo_root: None,
            cols: 80,
            exit_code: 0,
            duration_ms: 0,
            shell: "zsh".to_string(),
            host: "local".to_string(),
            user: "user".to_string(),
            git_branch: None,
            git_ahead: 0,
            git_modified: 0,
            git_untracked: 0,
            aws_profile: None,
            aws_region: None,
            gcloud_context: None,
            python_venv: None,
            node_version: None,
            rust_version: None,
            clock_hms: (0, 0, 0),
        }
    }
}

/// Collects fast local shell telemetry (< 3ms outside large git repos) for prompt rendering.
pub fn collect_prompt_render_context(
    cols: usize,
    exit_code: i32,
    duration_ms: u64,
    shell: String,
) -> PromptRenderContext {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let home_dir = dirs::home_dir();

    let mut repo_root: Option<PathBuf> = None;
    let mut git_branch: Option<String> = None;
    let mut git_ahead: usize = 0;
    let mut git_modified: usize = 0;
    let mut git_untracked: usize = 0;

    if let Some(git_ctx) = detect_git_context(&cwd) {
        let root = git_ctx.repo_root;
        git_branch = git_ctx.branch;
        if let Ok(out) = Command::new("git")
            .args([
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "--branch",
                "--untracked-files=normal",
            ])
            .current_dir(&root)
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            let (parsed_branch, ahead, modified, untracked) = parse_git_porcelain_summary(&text);
            if let Some(b) = parsed_branch {
                git_branch = Some(b);
            }
            git_ahead = ahead;
            git_modified = modified;
            git_untracked = untracked;
        }
        repo_root = Some(root);
    }

    let aws_profile = env_non_empty("AWS_PROFILE").or_else(|| env_non_empty("AWS_DEFAULT_PROFILE"));
    let aws_region = env_non_empty("AWS_REGION").or_else(|| env_non_empty("AWS_DEFAULT_REGION"));
    let gcloud_context =
        env_non_empty("CLOUDSDK_CORE_PROJECT").or_else(|| env_non_empty("GOOGLE_CLOUD_PROJECT"));

    let python_venv = detect_python_venv();
    let node_version = detect_node_version_fast(&cwd, repo_root.as_deref());
    let rust_version = detect_rust_version_fast(&cwd, repo_root.as_deref());

    let user = env_non_empty("USER")
        .or_else(|| env_non_empty("USERNAME"))
        .unwrap_or_else(|| "user".to_string());
    let host = resolve_short_hostname();
    let shell_name = normalize_shell_name(&shell);
    let clock_hms = current_local_hms();

    PromptRenderContext {
        cwd,
        home_dir,
        repo_root,
        cols: if cols == 0 { 80 } else { cols },
        exit_code,
        duration_ms,
        shell: shell_name,
        host,
        user,
        git_branch,
        git_ahead,
        git_modified,
        git_untracked,
        aws_profile,
        aws_region,
        gcloud_context,
        python_venv,
        node_version,
        rust_version,
        clock_hms,
    }
}

/// CLI entrypoint for `term_app --render-prompt --cols <N> --exit <N> --duration-ms <N> --shell <NAME>`.
pub fn run_render_prompt_cli(args: &[String]) -> String {
    let mut cols: usize = 80;
    let mut exit_code: i32 = 0;
    let mut duration_ms: u64 = 0;
    let mut shell = String::from("zsh");

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--cols" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(parsed) = val.parse::<usize>()
                    && parsed > 0
                {
                    cols = parsed;
                }
                i += 2;
            }
            "--exit" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(parsed) = val.parse::<i32>()
                {
                    exit_code = parsed;
                }
                i += 2;
            }
            "--duration-ms" => {
                if let Some(val) = args.get(i + 1)
                    && let Ok(parsed) = val.parse::<u64>()
                {
                    duration_ms = parsed;
                }
                i += 2;
            }
            "--shell" => {
                if let Some(val) = args.get(i + 1)
                    && !val.trim().is_empty()
                {
                    shell = val.trim().to_string();
                }
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    let prompt = read_native_prompt_config();
    let ctx = collect_prompt_render_context(cols, exit_code, duration_ms, shell.clone());
    let wrap_zsh = normalize_shell_name(&shell) == "zsh";
    render_ansi_prompt(&prompt, &ctx, wrap_zsh)
}

#[derive(Debug, Clone)]
struct RenderedSegment {
    kind: PromptSegment,
    text: String,
    bg: Rgb,
    fg: Rgb,
    text_fg: Rgb,
    bold: bool,
}

/// Renders a Tern-style 2-line TrueColor ANSI inline prompt with exact display-column alignment.
///
/// When `wrap_zsh` is `true`, every ANSI escape sequence and OSC 133 marker is wrapped in `%{...%}`
/// and literal `%` characters in segment text are escaped as `%%` so zsh's cursor column tracking
/// stays 100% accurate.
pub fn render_ansi_prompt(
    prompt: &TerminalPromptSettings,
    ctx: &PromptRenderContext,
    wrap_zsh: bool,
) -> String {
    let pal = ansi_palette(prompt.colors);
    let cols = if ctx.cols == 0 { 80 } else { ctx.cols };

    let mut left_items: Vec<RenderedSegment> = prompt
        .left_segments
        .iter()
        .copied()
        .filter_map(|seg| build_segment(seg, prompt, ctx, &pal))
        .collect();
    let mut right_items: Vec<RenderedSegment> = prompt
        .right_segments
        .iter()
        .copied()
        .filter_map(|seg| build_segment(seg, prompt, ctx, &pal))
        .collect();

    let (top_left, top_right, bottom_left) = match prompt.frame {
        PromptFrame::None => ("", "", ""),
        PromptFrame::Rounded => ("╭─ ", " ─╮", "╰─ "),
        PromptFrame::Square => ("┌─ ", " ─┐", "└─ "),
    };

    let frame_overhead = display_width(top_left) + display_width(top_right);
    fit_prompt_segments_to_width(
        &mut left_items,
        &mut right_items,
        prompt,
        cols,
        frame_overhead,
        !top_right.is_empty(),
    );

    let (left_ansi, left_width) = render_segment_group(&left_items, prompt, &pal, false, wrap_zsh);
    let (right_ansi, right_width) = render_segment_group(&right_items, prompt, &pal, true, wrap_zsh);

    let mut out = String::with_capacity(256);

    let has_top_line = !left_items.is_empty() || !right_items.is_empty();
    if has_top_line {
        if !top_left.is_empty() {
            push_fg(&mut out, pal.muted, wrap_zsh);
            push_text(&mut out, top_left, wrap_zsh);
            push_reset(&mut out, wrap_zsh);
        }

        out.push_str(&left_ansi);

        let has_right_side = !right_items.is_empty() || !top_right.is_empty();

        if has_right_side {
            let used = left_width + right_width + frame_overhead;
            let fill_len = cols.saturating_sub(used);
            if fill_len >= 3 {
                out.push(' ');
                push_fg(&mut out, LEADER_DOT_RGB, wrap_zsh);
                for _ in 0..(fill_len - 2) {
                    out.push('·');
                }
                push_reset(&mut out, wrap_zsh);
                out.push(' ');
            } else if fill_len == 2 {
                out.push_str("  ");
            } else if fill_len == 1 {
                out.push(' ');
            }
        }

        out.push_str(&right_ansi);

        if !top_right.is_empty() {
            push_fg(&mut out, pal.muted, wrap_zsh);
            push_text(&mut out, top_right, wrap_zsh);
            push_reset(&mut out, wrap_zsh);
        }

        out.push('\n');
    }

    // Line 2: optional frame bottom + OSC 133;A + prompt glyph + space + OSC 133;B
    if !bottom_left.is_empty() {
        push_fg(&mut out, pal.muted, wrap_zsh);
        push_text(&mut out, bottom_left, wrap_zsh);
        push_reset(&mut out, wrap_zsh);
    }

    push_esc(&mut out, "\x1b]133;A\x07", wrap_zsh);
    let glyph = sanitize_prompt_glyph(&prompt.custom_prompt_glyph);
    let glyph_rgb = if ctx.exit_code == 0 {
        pal.accent
    } else {
        ERROR_CORAL_RGB
    };
    push_fg(&mut out, glyph_rgb, wrap_zsh);
    push_text(&mut out, &glyph, wrap_zsh);
    push_reset(&mut out, wrap_zsh);
    out.push(' ');
    push_esc(&mut out, "\x1b]133;B\x07", wrap_zsh);

    out
}

fn render_segment_group(
    items: &[RenderedSegment],
    prompt: &TerminalPromptSettings,
    pal: &AnsiPalette,
    is_right: bool,
    wrap_zsh: bool,
) -> (String, usize) {
    let mut buf = String::new();
    let mut width: usize = 0;
    let is_blocks = prompt.fill == PromptFill::Blocks;

    for (idx, seg) in items.iter().enumerate() {
        if idx > 0 {
            if is_blocks {
                buf.push(' ');
                width += 1;
            } else {
                match prompt.separators {
                    PromptSeparator::Space => {
                        buf.push(' ');
                        width += 1;
                    }
                    PromptSeparator::Dot => {
                        push_fg(&mut buf, pal.muted, wrap_zsh);
                        push_text(&mut buf, " · ", wrap_zsh);
                        push_reset(&mut buf, wrap_zsh);
                        width += 3;
                    }
                    PromptSeparator::Bar => {
                        push_fg(&mut buf, pal.muted, wrap_zsh);
                        push_text(&mut buf, " │ ", wrap_zsh);
                        push_reset(&mut buf, wrap_zsh);
                        width += 3;
                    }
                    PromptSeparator::Words => {
                        let word = word_separator_for(seg.kind, is_right);
                        let sep = format!(" {word} ");
                        push_fg(&mut buf, pal.muted, wrap_zsh);
                        push_text(&mut buf, &sep, wrap_zsh);
                        push_reset(&mut buf, wrap_zsh);
                        width += display_width(&sep);
                    }
                }
            }
        }

        if is_blocks {
            push_bg_fg(&mut buf, seg.bg, seg.fg, wrap_zsh);
            if seg.bold {
                push_esc(&mut buf, "\x1b[1m", wrap_zsh);
            }
            buf.push(' ');
            push_text(&mut buf, &seg.text, wrap_zsh);
            buf.push(' ');
            push_reset(&mut buf, wrap_zsh);
            width += display_width(&seg.text) + 2;
        } else {
            push_fg(&mut buf, seg.text_fg, wrap_zsh);
            if seg.bold {
                push_esc(&mut buf, "\x1b[1m", wrap_zsh);
            }
            push_text(&mut buf, &seg.text, wrap_zsh);
            push_reset(&mut buf, wrap_zsh);
            width += display_width(&seg.text);
        }
    }

    (buf, width)
}

fn segment_group_width(
    items: &[RenderedSegment],
    prompt: &TerminalPromptSettings,
    is_right: bool,
) -> usize {
    let mut width = 0;
    let is_blocks = prompt.fill == PromptFill::Blocks;
    for (idx, seg) in items.iter().enumerate() {
        if idx > 0 {
            width += if is_blocks {
                1
            } else {
                match prompt.separators {
                    PromptSeparator::Space => 1,
                    PromptSeparator::Dot | PromptSeparator::Bar => 3,
                    PromptSeparator::Words => display_width(word_separator_for(seg.kind, is_right)) + 2,
                }
            };
        }
        width += display_width(&seg.text) + if is_blocks { 2 } else { 0 };
    }
    width
}

fn truncate_display_width(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    let target = max_width - 1;
    for ch in text.chars() {
        let w = char_display_width(ch);
        if used + w > target {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn shorten_directory_text(text: &str, max_width: usize) -> String {
    if display_width(text) <= max_width {
        return text.to_string();
    }
    // Prefer preserving the leaf directory name (`…/<leaf>`) before middle/tail truncation.
    if let Some((_, leaf)) = text.rsplit_once('/')
        && !leaf.is_empty()
    {
        let candidate = format!("…/{leaf}");
        if display_width(&candidate) <= max_width {
            return candidate;
        }
        return truncate_display_width(&candidate, max_width);
    }
    truncate_display_width(text, max_width)
}

fn total_line_width(
    left: &[RenderedSegment],
    right: &[RenderedSegment],
    prompt: &TerminalPromptSettings,
    frame_overhead: usize,
    has_top_right: bool,
) -> usize {
    let lw = segment_group_width(left, prompt, false);
    let rw = segment_group_width(right, prompt, true);
    let min_gap = if !left.is_empty() && (!right.is_empty() || has_top_right) {
        1
    } else {
        0
    };
    lw + rw + min_gap + frame_overhead
}

/// Ensures line 1 of the rendered ANSI prompt NEVER exceeds `cols` columns (preventing
/// broken multi-line badge wraps when zoomed in or inside narrow split panes).
fn fit_prompt_segments_to_width(
    left: &mut Vec<RenderedSegment>,
    right: &mut Vec<RenderedSegment>,
    prompt: &TerminalPromptSettings,
    cols: usize,
    frame_overhead: usize,
    has_top_right: bool,
) {
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 1. Shorten the Directory segment first (down to a readable 18-col floor).
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(dir_seg) = left.iter_mut().find(|s| s.kind == PromptSegment::Directory)
    {
        let cur_w = display_width(&dir_seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(18);
        if target_w < cur_w {
            dir_seg.text = shorten_directory_text(&dir_seg.text, target_w);
        }
    }
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 2. Progressively drop lowest-priority right segments (keeping ExitStatus last).
    const RIGHT_DROP_ORDER: &[PromptSegment] = &[
        PromptSegment::Shell,
        PromptSegment::Host,
        PromptSegment::Context,
        PromptSegment::NodeVersion,
        PromptSegment::RustVersion,
        PromptSegment::PythonVenv,
        PromptSegment::Clock,
        PromptSegment::CommandDuration,
        PromptSegment::ExitStatus,
    ];
    for &kind in RIGHT_DROP_ORDER {
        if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
            return;
        }
        if let Some(pos) = right.iter().rposition(|s| s.kind == kind) {
            right.remove(pos);
        }
    }
    while !right.is_empty()
        && total_line_width(left, right, prompt, frame_overhead, has_top_right) > cols
    {
        right.pop();
    }
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 3. Tighten Directory further down to 10 cols, then truncate Git branch down to 8 cols.
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(dir_seg) = left.iter_mut().find(|s| s.kind == PromptSegment::Directory)
    {
        let cur_w = display_width(&dir_seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(10);
        if target_w < cur_w {
            dir_seg.text = shorten_directory_text(&dir_seg.text, target_w);
        }
    }
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(git_seg) = left.iter_mut().find(|s| s.kind == PromptSegment::Git)
    {
        let cur_w = display_width(&git_seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(8);
        git_seg.text = truncate_display_width(&git_seg.text, target_w);
    }
    if total_line_width(left, right, prompt, frame_overhead, has_top_right) <= cols {
        return;
    }

    // 4. Drop non-directory left segments if still overflowing an ultra-narrow split.
    while left.len() > 1
        && total_line_width(left, right, prompt, frame_overhead, has_top_right) > cols
    {
        if let Some(pos) = left.iter().rposition(|s| s.kind != PromptSegment::Directory) {
            left.remove(pos);
        } else {
            break;
        }
    }

    // 5. Final hard clamp on the remaining segment so line 1 strictly fits within `cols`.
    let overflow =
        total_line_width(left, right, prompt, frame_overhead, has_top_right).saturating_sub(cols);
    if overflow > 0
        && let Some(seg) = left.first_mut()
    {
        let cur_w = display_width(&seg.text);
        let target_w = cur_w.saturating_sub(overflow).max(1);
        seg.text = truncate_display_width(&seg.text, target_w);
    }
}

fn build_segment(
    seg: PromptSegment,
    prompt: &TerminalPromptSettings,
    ctx: &PromptRenderContext,
    pal: &AnsiPalette,
) -> Option<RenderedSegment> {
    let show_icon = prompt.icons;

    match seg {
        PromptSegment::OsIcon => {
            let text = if show_icon {
                if cfg!(target_os = "macos") {
                    "\u{f8ff}".to_string()
                } else {
                    "●".to_string()
                }
            } else if cfg!(target_os = "macos") {
                "mac".to_string()
            } else if cfg!(target_os = "linux") {
                "linux".to_string()
            } else {
                "os".to_string()
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.dir_bg,
                fg: pal.dir_fg,
                text_fg: OS_TEXT_RGB,
                bold: false,
            })
        }
        PromptSegment::Directory => {
            let text = format_prompt_directory(
                &ctx.cwd,
                ctx.repo_root.as_deref(),
                ctx.home_dir.as_deref(),
                prompt.directory_style,
            );
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.dir_bg,
                fg: pal.dir_fg,
                text_fg: pal.dir_text,
                bold: true,
            })
        }
        PromptSegment::Git => {
            let branch = ctx.git_branch.as_deref()?;
            let text = format_prompt_git(
                branch,
                ctx.git_ahead,
                ctx.git_modified,
                ctx.git_untracked,
                prompt.git_style,
            );
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.git_bg,
                fg: pal.git_fg,
                text_fg: pal.git_text,
                bold: false,
            })
        }
        PromptSegment::CommandDuration => {
            if ctx.duration_ms == 0 {
                return None;
            }
            Some(RenderedSegment {
                kind: seg,
                text: format_duration_compact(ctx.duration_ms),
                bg: pal.dur_bg,
                fg: pal.dur_fg,
                text_fg: pal.dur_text,
                bold: false,
            })
        }
        PromptSegment::NodeVersion => {
            let ver = ctx.node_version.as_deref()?;
            let text = format!("node {}", ver.trim_start_matches('v'));
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::RustVersion => {
            let ver = ctx.rust_version.as_deref()?;
            let text = if ver == "rust" {
                "rust".to_string()
            } else {
                format!("rs {ver}")
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::PythonVenv => {
            let venv = ctx.python_venv.as_deref()?;
            Some(RenderedSegment {
                kind: seg,
                text: format!("({venv})"),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::Context => {
            let text = if let Some(profile) = ctx.aws_profile.as_deref() {
                if let Some(region) = ctx.aws_region.as_deref() {
                    format!("aws {profile} ({region})")
                } else {
                    format!("aws {profile}")
                }
            } else if let Some(gc) = ctx.gcloud_context.as_deref() {
                format!("gcp {gc}")
            } else if !ctx.user.is_empty() && !ctx.host.is_empty() {
                format!("{}@{}", ctx.user, ctx.host)
            } else {
                return None;
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: if ctx.aws_profile.is_some() || ctx.gcloud_context.is_some() {
                    pal.dur_text
                } else {
                    pal.meta_text
                },
                bold: false,
            })
        }
        PromptSegment::ExitStatus => {
            if ctx.exit_code == 0 {
                return None;
            }
            let text = if show_icon {
                format!("✗ {}", ctx.exit_code)
            } else {
                format!("× {}", ctx.exit_code)
            };
            Some(RenderedSegment {
                kind: seg,
                text,
                bg: pal.error,
                fg: Rgb(0xFF, 0xFF, 0xFF),
                text_fg: pal.error,
                bold: true,
            })
        }
        PromptSegment::Clock => {
            let (h, m, s) = ctx.clock_hms;
            Some(RenderedSegment {
                kind: seg,
                text: format_clock_hms(h, m, s, prompt.clock_style),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::Host => {
            if ctx.host.is_empty() {
                return None;
            }
            Some(RenderedSegment {
                kind: seg,
                text: ctx.host.clone(),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
        PromptSegment::Shell => {
            if ctx.shell.is_empty() {
                return None;
            }
            Some(RenderedSegment {
                kind: seg,
                text: ctx.shell.clone(),
                bg: pal.meta_bg,
                fg: pal.meta_fg,
                text_fg: pal.meta_text,
                bold: false,
            })
        }
    }
}

fn word_separator_for(seg: PromptSegment, is_right: bool) -> &'static str {
    match seg {
        PromptSegment::Git => "on",
        PromptSegment::NodeVersion | PromptSegment::RustVersion | PromptSegment::PythonVenv => {
            "via"
        }
        PromptSegment::Clock => "at",
        PromptSegment::Directory => "in",
        PromptSegment::CommandDuration => "took",
        _ if is_right => "at",
        _ => "on",
    }
}

pub(crate) fn sanitize_prompt_glyph(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '\'' && *c != '\\' && *c != '`')
        .filter(|c| !is_nerd_font_pua(*c))
        .take(4)
        .collect();
    if cleaned.is_empty() {
        "❯".to_string()
    } else {
        cleaned
    }
}

fn is_nerd_font_pua(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FE)
}

fn push_esc(out: &mut String, seq: &str, wrap_zsh: bool) {
    if wrap_zsh {
        out.push_str("%{");
        out.push_str(seq);
        out.push_str("%}");
    } else {
        out.push_str(seq);
    }
}

fn push_fg(out: &mut String, rgb: Rgb, wrap_zsh: bool) {
    let seq = format!("\x1b[38;2;{};{};{}m", rgb.0, rgb.1, rgb.2);
    push_esc(out, &seq, wrap_zsh);
}

fn push_bg_fg(out: &mut String, bg: Rgb, fg: Rgb, wrap_zsh: bool) {
    let seq = format!(
        "\x1b[48;2;{};{};{}m\x1b[38;2;{};{};{}m",
        bg.0, bg.1, bg.2, fg.0, fg.1, fg.2
    );
    push_esc(out, &seq, wrap_zsh);
}

fn push_reset(out: &mut String, wrap_zsh: bool) {
    push_esc(out, "\x1b[0m", wrap_zsh);
}

fn push_text(out: &mut String, text: &str, wrap_zsh: bool) {
    if wrap_zsh && text.contains('%') {
        for ch in text.chars() {
            if ch == '%' {
                out.push_str("%%");
            } else {
                out.push(ch);
            }
        }
    } else {
        out.push_str(text);
    }
}

fn char_display_width(c: char) -> usize {
    if c.is_control() {
        return 0;
    }
    let cp = c as u32;
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200D
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
    ) {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

fn display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

pub fn format_prompt_directory(
    cwd: &Path,
    repo_root: Option<&Path>,
    home_dir: Option<&Path>,
    style: PromptDirectoryStyle,
) -> String {
    let full_path = format_full_path(cwd, home_dir);

    match style {
        PromptDirectoryStyle::FullPath => full_path,
        PromptDirectoryStyle::FromRepo => {
            if let Some(root) = repo_root
                && let Ok(rel) = cwd.strip_prefix(root)
                && let Some(repo_name) = root
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
            {
                if rel.as_os_str().is_empty() {
                    return repo_name.to_string();
                }
                return format!("{repo_name}/{}", rel.display());
            }
            full_path
        }
        PromptDirectoryStyle::LastThree => {
            if full_path == "/" || full_path == "~" {
                return full_path;
            }
            let segments: Vec<&str> = full_path
                .split('/')
                .filter(|seg| !seg.is_empty())
                .collect();
            if segments.len() <= 3 {
                full_path
            } else {
                let tail = &segments[segments.len() - 3..];
                format!("…/{}", tail.join("/"))
            }
        }
        PromptDirectoryStyle::LastOnly => {
            if let Some(home) = home_dir
                && cwd == home
            {
                return "~".to_string();
            }
            cwd.file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| "/".to_string())
        }
    }
}

fn format_full_path(cwd: &Path, home_dir: Option<&Path>) -> String {
    if let Some(home) = home_dir
        && let Ok(rel) = cwd.strip_prefix(home)
    {
        if rel.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", rel.display());
    }
    let display = cwd.display().to_string();
    if display.is_empty() {
        "/".to_string()
    } else {
        display
    }
}

pub fn format_prompt_git(
    branch: &str,
    ahead: usize,
    modified: usize,
    untracked: usize,
    style: PromptGitStyle,
) -> String {
    let dirty = ahead > 0 || modified > 0 || untracked > 0;
    match style {
        PromptGitStyle::Counts => {
            let mut out = branch.to_string();
            if ahead > 0 {
                out.push_str(&format!(" ↑{ahead}"));
            }
            if modified > 0 {
                out.push_str(&format!(" !{modified}"));
            }
            if untracked > 0 {
                out.push_str(&format!(" ?{untracked}"));
            }
            out
        }
        PromptGitStyle::Symbols => {
            let mut syms = String::new();
            if modified > 0 {
                syms.push('!');
            }
            if ahead > 0 {
                syms.push('↑');
            }
            if untracked > 0 {
                syms.push('?');
            }
            if syms.is_empty() {
                branch.to_string()
            } else {
                format!("{branch} [{syms}]")
            }
        }
        PromptGitStyle::Compact => {
            if dirty {
                format!("{branch} *")
            } else {
                branch.to_string()
            }
        }
        PromptGitStyle::BranchOnly => branch.to_string(),
        PromptGitStyle::GitParen => {
            if dirty {
                format!("git:({branch})*")
            } else {
                format!("git:({branch})")
            }
        }
    }
}

pub fn format_clock_hms(hour: u32, minute: u32, second: u32, style: PromptClockStyle) -> String {
    let h = hour % 24;
    let m = minute % 60;
    let s = second % 60;
    match style {
        PromptClockStyle::Hour24 => format!("{h:02}:{m:02}"),
        PromptClockStyle::Hour24WithSeconds => format!("{h:02}:{m:02}:{s:02}"),
        PromptClockStyle::Hour12 => {
            let (h12, meridiem) = match h {
                0 => (12, "AM"),
                1..=11 => (h, "AM"),
                12 => (12, "PM"),
                _ => (h - 12, "PM"),
            };
            format!("{h12}:{m:02} {meridiem}")
        }
    }
}

pub fn format_duration_compact(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else if ms < 3_600_000 {
        let total_s = ms / 1_000;
        let mins = total_s / 60;
        let secs = total_s % 60;
        format!("{mins}m{secs:02}s")
    } else {
        let total_s = ms / 1_000;
        let hours = total_s / 3_600;
        let mins = (total_s % 3_600) / 60;
        format!("{hours}h{mins:02}m")
    }
}

pub fn parse_git_porcelain_summary(stdout: &str) -> (Option<String>, usize, usize, usize) {
    let mut branch: Option<String> = None;
    let mut ahead: usize = 0;
    let mut modified: usize = 0;
    let mut untracked: usize = 0;

    for line in stdout.lines() {
        if let Some(branch_line) = line.strip_prefix("## ") {
            let (branch_part, tracking_part) = branch_line
                .split_once("...")
                .map(|(b, t)| (b, Some(t)))
                .unwrap_or((branch_line, None));
            let trimmed = branch_part.trim();
            let cleaned = trimmed
                .strip_prefix("No commits yet on ")
                .or_else(|| trimmed.strip_prefix("Initial commit on "))
                .unwrap_or(trimmed);
            if !cleaned.is_empty() && !cleaned.starts_with("HEAD (") {
                branch = Some(cleaned.to_string());
            }
            if let Some(tracking) = tracking_part
                && let Some(open) = tracking.find('[')
                && let Some(after) = tracking.get(open + 1..)
                && let Some(close) = after.find(']')
                && let Some(inner) = after.get(..close)
            {
                for part in inner.split(',') {
                    if let Some(n) = part.trim().strip_prefix("ahead ") {
                        ahead = n.trim().parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }

        let bytes = line.as_bytes();
        if bytes.len() < 2 {
            continue;
        }
        if bytes[0] == b'?' && bytes[1] == b'?' {
            untracked += 1;
        } else if bytes[0] != b' ' || bytes[1] != b' ' {
            modified += 1;
        }
    }

    (branch, ahead, modified, untracked)
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn normalize_shell_name(shell_hint: &str) -> String {
    let trimmed = shell_hint.trim();
    if !trimmed.is_empty()
        && let Some(base) = Path::new(trimmed).file_name().and_then(|s| s.to_str())
        && !base.is_empty()
    {
        return base.to_string();
    }
    std::env::var("SHELL")
        .ok()
        .and_then(|s| {
            Path::new(&s)
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "zsh".to_string())
}

fn detect_python_venv() -> Option<String> {
    if let Some(venv_path) = env_non_empty("VIRTUAL_ENV") {
        let name = Path::new(&venv_path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("venv");
        return Some(name.to_string());
    }
    env_non_empty("CONDA_DEFAULT_ENV")
}

fn read_node_marker(dir: &Path) -> Option<String> {
    for name in [".nvmrc", ".node-version"] {
        let candidate = dir.join(name);
        if let Ok(content) = std::fs::read_to_string(&candidate)
            && let Some(line) = content.lines().map(str::trim).find(|l| !l.is_empty())
        {
            return Some(if line.starts_with('v') {
                line.to_string()
            } else {
                format!("v{line}")
            });
        }
    }
    None
}

fn detect_node_version_fast(cwd: &Path, repo_root: Option<&Path>) -> Option<String> {
    if let Some(ver) = read_node_marker(cwd).or_else(|| repo_root.and_then(read_node_marker)) {
        return Some(ver);
    }
    let has_pkg = cwd.join("package.json").is_file()
        || repo_root.is_some_and(|r| r != cwd && r.join("package.json").is_file());
    if has_pkg
        && let Some(nvm_bin) = env_non_empty("NVM_BIN")
        && let Some(ver) = Path::new(&nvm_bin)
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
    {
        return Some(ver.to_string());
    }
    None
}

fn read_rust_toolchain_channel(dir: &Path) -> Option<String> {
    let toml_path = dir.join("rust-toolchain.toml");
    if let Ok(content) = std::fs::read_to_string(&toml_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("channel")
                && let Some((_, val)) = rest.split_once('=')
            {
                let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    let plain_path = dir.join("rust-toolchain");
    if let Ok(content) = std::fs::read_to_string(&plain_path)
        && let Some(line) = content.lines().map(str::trim).find(|l| !l.is_empty())
    {
        return Some(line.to_string());
    }
    None
}

fn detect_rust_version_fast(cwd: &Path, repo_root: Option<&Path>) -> Option<String> {
    if let Some(ch) = read_rust_toolchain_channel(cwd)
        .or_else(|| repo_root.and_then(read_rust_toolchain_channel))
    {
        return Some(ch);
    }
    let has_cargo = cwd.join("Cargo.toml").is_file()
        || repo_root.is_some_and(|r| r != cwd && r.join("Cargo.toml").is_file());
    if has_cargo {
        return env_non_empty("RUSTUP_TOOLCHAIN").or_else(|| Some("rust".to_string()));
    }
    None
}

fn resolve_short_hostname() -> String {
    for key in ["HOST", "HOSTNAME"] {
        if let Some(raw) = env_non_empty(key) {
            let short = raw.split('.').next().unwrap_or("").trim();
            if !short.is_empty() {
                return short.to_string();
            }
        }
    }
    #[cfg(unix)]
    {
        if let Some(host) = posix_short_hostname() {
            return host;
        }
    }
    "local".to_string()
}

#[cfg(unix)]
fn posix_short_hostname() -> Option<String> {
    unsafe extern "C" {
        fn gethostname(name: *mut std::ffi::c_char, len: usize) -> std::ffi::c_int;
    }
    let mut buf = [0u8; 256];
    let rc = unsafe { gethostname(buf.as_mut_ptr().cast::<std::ffi::c_char>(), buf.len() - 1) };
    if rc != 0 {
        return None;
    }
    let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let raw = std::str::from_utf8(&buf[..nul_pos]).ok()?;
    let short = raw.split('.').next().unwrap_or("").trim();
    if short.is_empty() {
        None
    } else {
        Some(short.to_string())
    }
}

#[cfg(unix)]
fn current_local_hms() -> (u32, u32, u32) {
    #[repr(C)]
    struct PosixTm {
        tm_sec: std::ffi::c_int,
        tm_min: std::ffi::c_int,
        tm_hour: std::ffi::c_int,
        tm_mday: std::ffi::c_int,
        tm_mon: std::ffi::c_int,
        tm_year: std::ffi::c_int,
        tm_wday: std::ffi::c_int,
        tm_yday: std::ffi::c_int,
        tm_isdst: std::ffi::c_int,
        tm_gmtoff: std::ffi::c_long,
        tm_zone: *const std::ffi::c_char,
        _pad: [u64; 4],
    }

    unsafe extern "C" {
        fn localtime_r(timep: *const std::ffi::c_long, result: *mut PosixTm) -> *mut PosixTm;
    }

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as std::ffi::c_long)
        .unwrap_or(0);
    let mut out = PosixTm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
        _pad: [0; 4],
    };
    let res = unsafe { localtime_r(&secs, &mut out) };
    if res.is_null() {
        return utc_hms_fallback();
    }
    (
        out.tm_hour.clamp(0, 23) as u32,
        out.tm_min.clamp(0, 59) as u32,
        out.tm_sec.clamp(0, 59) as u32,
    )
}

#[cfg(not(unix))]
fn current_local_hms() -> (u32, u32, u32) {
    utc_hms_fallback()
}

fn utc_hms_fallback() -> (u32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day_secs = secs % 86_400;
    let h = (day_secs / 3600) as u32;
    let m = ((day_secs % 3600) / 60) as u32;
    let s = (day_secs % 60) as u32;
    (h, m, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_zsh_and_ansi(s: &str) -> String {
        let mut out = String::new();
        let bytes = s.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && bytes.get(i + 1) == Some(&b'{') {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'%' && bytes[i + 1] == b'}') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i] == b'%' && bytes.get(i + 1) == Some(&b'%') {
                out.push('%');
                i += 2;
                continue;
            }
            if bytes[i] == 0x1b {
                i += 1;
                if bytes.get(i) == Some(&b'[') {
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                    i = (i + 1).min(bytes.len());
                    continue;
                } else if bytes.get(i) == Some(&b']') {
                    i += 1;
                    while i < bytes.len() && bytes[i] != 0x07 {
                        i += 1;
                    }
                    i = (i + 1).min(bytes.len());
                    continue;
                }
            }
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn sample_ctx() -> PromptRenderContext {
        PromptRenderContext {
            cwd: PathBuf::from("/Users/justin/dev-workspace"),
            home_dir: Some(PathBuf::from("/Users/justin")),
            repo_root: Some(PathBuf::from("/Users/justin/dev-workspace")),
            cols: 90,
            exit_code: 0,
            duration_ms: 0,
            shell: "zsh".to_string(),
            host: "mbp".to_string(),
            user: "justin".to_string(),
            git_branch: Some("main".to_string()),
            git_ahead: 0,
            git_modified: 0,
            git_untracked: 0,
            aws_profile: Some("dev-profile".to_string()),
            aws_region: None,
            gcloud_context: None,
            python_venv: None,
            node_version: None,
            rust_version: None,
            clock_hms: (14, 11, 15),
        }
    }

    #[test]
    fn should_use_native_prompt_handles_enabled_and_p10k_presence() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = TerminalPromptSettings::default();

        // Default preset (Classic) + enabled => true
        assert!(should_use_native_prompt(&settings, Some(dir.path())));

        // Disabled => false regardless of preset
        settings.enabled = false;
        assert!(!should_use_native_prompt(&settings, Some(dir.path())));

        // P10kConfig without ~/.p10k.zsh => STILL true (never regress to user@host %)
        settings.enabled = true;
        settings.preset = PromptPreset::P10kConfig;
        assert!(should_use_native_prompt(&settings, Some(dir.path())));
        assert!(should_use_native_prompt(&settings, None));

        // P10kConfig WITH ~/.p10k.zsh => false (defer to user's p10k config)
        std::fs::write(dir.path().join(".p10k.zsh"), "# p10k\n").unwrap();
        assert!(!should_use_native_prompt(&settings, Some(dir.path())));

        // Any other preset WITH ~/.p10k.zsh => true
        settings.preset = PromptPreset::Tern;
        assert!(should_use_native_prompt(&settings, Some(dir.path())));
    }

    #[test]
    fn config_roundtrip_and_bounded_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native-prompt.json");

        let mut prompt = TerminalPromptSettings::default();
        prompt.apply_preset(PromptPreset::TokyoNight);
        prompt.custom_prompt_glyph = "»".to_string();

        write_native_prompt_config_to(&path, &prompt).unwrap();
        let loaded = read_native_prompt_config_from(&path);
        assert_eq!(loaded, prompt);

        // Oversized (>64 KiB) file safely falls back to Default
        let oversized = vec![b' '; (MAX_PROMPT_CONFIG_BYTES as usize) + 128];
        std::fs::write(&path, oversized).unwrap();
        let fallback = read_native_prompt_config_from(&path);
        assert_eq!(fallback, TerminalPromptSettings::default());
    }

    #[test]
    fn renders_two_line_tern_prompt_with_exact_width_and_zsh_wrapping() {
        let prompt = TerminalPromptSettings::default();
        let ctx = sample_ctx();

        let rendered = render_ansi_prompt(&prompt, &ctx, true);
        assert!(rendered.contains("%{\x1b]133;A\x07%}"));
        assert!(rendered.contains("%{\x1b]133;B\x07%}"));
        assert!(rendered.contains("%{\x1b[38;2;"));
        assert!(rendered.contains("%{\x1b[0m%}"));

        let visible = strip_zsh_and_ansi(&rendered);
        let lines: Vec<&str> = visible.split('\n').collect();
        assert_eq!(lines.len(), 2, "expected 2-line prompt, got: {visible:?}");
        assert_eq!(
            display_width(lines[0]),
            ctx.cols,
            "line 1 must align to exact terminal columns: {:?}",
            lines[0]
        );
        assert!(lines[0].contains("~/dev-workspace"));
        assert!(lines[0].contains("main"));
        assert!(lines[0].contains("aws dev-profile"));
        assert!(lines[0].contains("14:11:15"));
        assert!(lines[0].contains("···"));
        assert_eq!(lines[1], "❯ ");

        // Unwrapped mode omits %{...%}
        let raw = render_ansi_prompt(&prompt, &ctx, false);
        assert!(!raw.contains("%{"));
        assert!(!raw.contains("%}"));
        assert!(raw.contains("\x1b]133;A\x07"));
    }

    #[test]
    fn error_exit_code_turns_glyph_coral_red_and_shows_exit_status() {
        let prompt = TerminalPromptSettings::default();
        let mut ctx = sample_ctx();
        ctx.exit_code = 127;

        let rendered = render_ansi_prompt(&prompt, &ctx, true);
        let red_seq = format!(
            "\x1b[38;2;{};{};{}m",
            ERROR_CORAL_RGB.0, ERROR_CORAL_RGB.1, ERROR_CORAL_RGB.2
        );
        assert!(rendered.contains(&red_seq));

        let visible = strip_zsh_and_ansi(&rendered);
        assert!(visible.contains("✗ 127"));
    }

    #[test]
    fn blocks_vs_text_and_frames_and_separators_and_styles() {
        let mut ctx = sample_ctx();
        ctx.cwd = PathBuf::from("/Users/justin/dev-workspace/crates/term_core");
        ctx.git_ahead = 2;
        ctx.git_modified = 3;
        ctx.git_untracked = 1;
        ctx.duration_ms = 1_250;
        ctx.cols = 110;

        // Blocks mode emits 48;2; background escapes
        let blocks_prompt = TerminalPromptSettings {
            fill: PromptFill::Blocks,
            frame: PromptFrame::Rounded,
            ..Default::default()
        };
        let blocks_out = render_ansi_prompt(&blocks_prompt, &ctx, false);
        assert!(blocks_out.contains("\x1b[48;2;"));
        let blocks_vis = strip_zsh_and_ansi(&blocks_out);
        let lines: Vec<&str> = blocks_vis.split('\n').collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("╭─ "));
        assert!(lines[0].ends_with(" ─╮"));
        assert_eq!(display_width(lines[0]), ctx.cols);
        assert!(lines[1].starts_with("╰─ ❯ "));

        // Square frame + Words separator + Symbols git + FromRepo dir + Hour12 clock
        let words_prompt = TerminalPromptSettings {
            fill: PromptFill::Text,
            frame: PromptFrame::Square,
            separators: PromptSeparator::Words,
            git_style: PromptGitStyle::Symbols,
            directory_style: PromptDirectoryStyle::FromRepo,
            clock_style: PromptClockStyle::Hour12,
            ..Default::default()
        };
        let words_out = render_ansi_prompt(&words_prompt, &ctx, false);
        assert!(!words_out.contains("\x1b[48;2;"));
        let words_vis = strip_zsh_and_ansi(&words_out);
        let wlines: Vec<&str> = words_vis.split('\n').collect();
        assert!(wlines[0].starts_with("┌─ "));
        assert!(wlines[0].ends_with(" ─┐"));
        assert!(wlines[0].contains("dev-workspace/crates/term_core"));
        assert!(wlines[0].contains(" on main [!↑?]"));
        assert!(wlines[0].contains(" took 1.2s") || wlines[0].contains(" took 1.3s"));
        assert!(wlines[0].contains("2:11 PM"));
        assert!(wlines[1].starts_with("└─ ❯ "));
        assert_eq!(display_width(wlines[0]), ctx.cols);

        // Bar separator + GitParen + LastOnly + Hour24
        let bar_prompt = TerminalPromptSettings {
            separators: PromptSeparator::Bar,
            git_style: PromptGitStyle::GitParen,
            directory_style: PromptDirectoryStyle::LastOnly,
            clock_style: PromptClockStyle::Hour24,
            ..Default::default()
        };
        let bar_vis = strip_zsh_and_ansi(&render_ansi_prompt(&bar_prompt, &ctx, false));
        assert!(bar_vis.contains(" │ "));
        assert!(bar_vis.contains("term_core"));
        assert!(bar_vis.contains("git:(main)*"));
        assert!(bar_vis.contains("14:11"));
        assert!(!bar_vis.contains("14:11:15"));
    }

    #[test]
    fn escapes_literal_percent_in_zsh_mode_without_breaking_alignment() {
        let prompt = TerminalPromptSettings::default();
        let mut ctx = sample_ctx();
        ctx.cwd = PathBuf::from("/Users/justin/100%done");
        ctx.cols = 88;

        let rendered = render_ansi_prompt(&prompt, &ctx, true);
        assert!(rendered.contains("100%%done"));
        let visible = strip_zsh_and_ansi(&rendered);
        let line1 = visible.lines().next().unwrap();
        assert!(line1.contains("100%done"));
        assert_eq!(display_width(line1), ctx.cols);
    }

    #[test]
    fn all_presets_and_color_schemes_emit_zero_nerd_font_pua_glyphs() {
        let mut ctx = sample_ctx();
        ctx.exit_code = 1;
        ctx.duration_ms = 2_400;
        ctx.node_version = Some("v22.1.0".to_string());
        ctx.rust_version = Some("1.84.0".to_string());
        ctx.python_venv = Some(".venv".to_string());

        for preset in PromptPreset::ALL {
            let mut prompt = TerminalPromptSettings::default();
            prompt.apply_preset(*preset);
            prompt.left_segments = vec![
                PromptSegment::OsIcon,
                PromptSegment::Directory,
                PromptSegment::Git,
                PromptSegment::CommandDuration,
            ];
            prompt.right_segments = vec![
                PromptSegment::ExitStatus,
                PromptSegment::NodeVersion,
                PromptSegment::RustVersion,
                PromptSegment::PythonVenv,
                PromptSegment::Context,
                PromptSegment::Host,
                PromptSegment::Shell,
                PromptSegment::Clock,
            ];

            let rendered = render_ansi_prompt(&prompt, &ctx, true);
            for ch in rendered.chars() {
                assert!(
                    !is_nerd_font_pua(ch),
                    "preset {preset:?} emitted Nerd Font PUA char U+{:04X}",
                    ch as u32
                );
            }
        }

        for scheme in PromptColorScheme::ALL {
            for fill in PromptFill::ALL {
                let prompt = TerminalPromptSettings {
                    colors: *scheme,
                    fill: *fill,
                    ..Default::default()
                };
                let rendered = render_ansi_prompt(&prompt, &ctx, true);
                for ch in rendered.chars() {
                    assert!(
                        !is_nerd_font_pua(ch),
                        "scheme {scheme:?} ({fill:?}) emitted Nerd Font PUA char U+{:04X}",
                        ch as u32
                    );
                }
            }
        }
    }

    #[test]
    fn directory_git_clock_duration_and_porcelain_helpers() {
        let home = Path::new("/Users/justin");
        let repo = Path::new("/Users/justin/work/term-emu");
        let cwd = Path::new("/Users/justin/work/term-emu/crates/term_app");

        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::FullPath),
            "~/work/term-emu/crates/term_app"
        );
        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::FromRepo),
            "term-emu/crates/term_app"
        );
        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::LastThree),
            "…/term-emu/crates/term_app"
        );
        assert_eq!(
            format_prompt_directory(cwd, Some(repo), Some(home), PromptDirectoryStyle::LastOnly),
            "term_app"
        );

        assert_eq!(
            format_prompt_git("main", 2, 3, 1, PromptGitStyle::Counts),
            "main ↑2 !3 ?1"
        );
        assert_eq!(
            format_prompt_git("main", 0, 1, 0, PromptGitStyle::Compact),
            "main *"
        );
        assert_eq!(
            format_prompt_git("main", 1, 2, 3, PromptGitStyle::BranchOnly),
            "main"
        );

        assert_eq!(format_clock_hms(14, 32, 8, PromptClockStyle::Hour24), "14:32");
        assert_eq!(
            format_clock_hms(14, 32, 8, PromptClockStyle::Hour24WithSeconds),
            "14:32:08"
        );
        assert_eq!(
            format_clock_hms(0, 5, 9, PromptClockStyle::Hour12),
            "12:05 AM"
        );

        assert_eq!(format_duration_compact(420), "420ms");
        assert_eq!(format_duration_compact(2_400), "2.4s");
        assert_eq!(format_duration_compact(65_000), "1m05s");
        assert_eq!(format_duration_compact(3_720_000), "1h02m");

        let sample = "## main...origin/main [ahead 2, behind 1]\n M a.rs\nA  b.rs\n?? c.txt\n";
        let (branch, ahead, modified, untracked) = parse_git_porcelain_summary(sample);
        assert_eq!(branch.as_deref(), Some("main"));
        assert_eq!(ahead, 2);
        assert_eq!(modified, 2);
        assert_eq!(untracked, 1);
    }

    #[test]
    fn narrow_or_zoomed_terminal_never_wraps_prompt_line_one() {
        let prompt = TerminalPromptSettings {
            fill: PromptFill::Blocks,
            frame: PromptFrame::Square,
            left_segments: vec![
                PromptSegment::OsIcon,
                PromptSegment::Directory,
                PromptSegment::Git,
            ],
            right_segments: vec![
                PromptSegment::ExitStatus,
                PromptSegment::Context,
                PromptSegment::Clock,
            ],
            ..TerminalPromptSettings::default()
        };

        for cols in [36usize, 52, 68, 76, 90, 120] {
            let ctx = PromptRenderContext {
                cwd: PathBuf::from(
                    "/Users/test/term-emu/.worktrees/unified-titlebar-traffic-lights",
                ),
                home_dir: Some(PathBuf::from("/Users/test")),
                repo_root: Some(PathBuf::from(
                    "/Users/test/term-emu/.worktrees/unified-titlebar-traffic-lights",
                )),
                git_branch: Some("main".to_string()),
                git_modified: 2,
                git_untracked: 5,
                aws_profile: Some("dev-profile".to_string()),
                exit_code: 2,
                clock_hms: (15, 7, 19),
                cols,
                shell: "zsh".to_string(),
                ..PromptRenderContext::default()
            };

            let rendered = render_ansi_prompt(&prompt, &ctx, false);
            let line1 = rendered.lines().next().expect("line 1 present");
            let plain = strip_zsh_and_ansi(line1);
            let w = display_width(&plain);
            assert!(
                w <= cols,
                "prompt line 1 width {w} exceeded cols {cols}: {plain:?}"
            );
        }
    }
}
