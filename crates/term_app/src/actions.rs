use gpui_kit::{
    Action, App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, Menu, MenuItem,
    actions,
};
use std::collections::HashMap;
use std::rc::Rc;

/// Snapshot of `gpui_kit::init(cx)`'s built-in component keybindings (Input/Editor
/// Backspace, Delete, Enter, arrows, undo/redo, copy/paste, Dialog, Select, etc.)
/// so live shortcut rebinding never wipes out framework editing keys.
struct BaseKitKeybindings(Vec<KeyBinding>);
impl Global for BaseKitKeybindings {}

pub fn snapshot_base_keybindings(cx: &mut App) {
    let bindings: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
    cx.set_global(BaseKitKeybindings(bindings));
}

actions!(
    term_emu,
    [
        Quit,
        NewTab,
        RenameTab,
        ChangeFolder,
        ClosePane,
        CloseTab,
        SplitRight,
        SplitDown,
        ToggleMaximizePane,
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        MovePaneLeft,
        MovePaneRight,
        MovePaneUp,
        MovePaneDown,
        RebalancePanes,
        NextTab,
        PrevTab,
        SelectTab1,
        SelectTab2,
        SelectTab3,
        SelectTab4,
        SelectTab5,
        SelectTab6,
        SelectTab7,
        SelectTab8,
        SelectTab9,
        CycleLayout,
        ToggleRail,
        OpenThemePicker,
        ToggleFilesPanel,
        ToggleGitPanel,
        ToggleCommandPalette,
        OpenAgent,
        OpenAgentHistory,
        ToggleFoldWork,
        OpenBrowser,
        PopOutPaneToPip,
        ToggleSecretsVault,
        ToggleMemory,
        ToggleAgentInterface,
        ToggleAutomations,
        ToggleSkillsMarketplace,
        ToggleMcpMarketplace,
        ToggleUsageInsights,
        ToggleNotifications,
        JumpToLatestNotification,
        ToggleDoNotDisturb,
        ToggleSettings,
        CheckForUpdates,
        ToggleFind,
        SaveFile,
        PaletteNextFilter,
        PalettePrevFilter,
        CopySelection,
        PasteClipboard,
        ClearTerminal,
        TerminalTab,
        TerminalBackTab,
        AgentComposerTab,
        AgentComposerBackTab,
        AgentComposerUp,
        AgentComposerDown,
        DiffKeepHunk,
        DiffRejectHunk,
        DiffNextHunk,
        DiffPrevHunk,
        ZoomIn,
        ZoomOut,
        ResetZoom,
    ]
);

pub struct ShortcutDef {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub default_binding: &'static str,
    pub context: Option<&'static str>,
    make_action: fn() -> Box<dyn Action>,
}

macro_rules! shortcut_def {
    ($id:expr, $label:expr, $group:expr, $default:expr, $ctx:expr, $action:expr) => {
        ShortcutDef {
            id: $id,
            label: $label,
            group: $group,
            default_binding: $default,
            context: $ctx,
            make_action: || Box::new($action),
        }
    };
}

pub const SHORTCUT_DEFS: &[ShortcutDef] = &[
    shortcut_def!("cycle_layout", "Cycle workspace layout (5 styles)", "Layouts", "ctrl-cmd-l", None, CycleLayout),
    shortcut_def!("toggle_rail", "Toggle Rail sidebar", "Layouts", "cmd-b", None, ToggleRail),
    shortcut_def!("open_theme_picker", "Open Theme Picker (live preview)", "Navigation", "ctrl-cmd-t", None, OpenThemePicker),
    shortcut_def!("toggle_files", "Toggle Files & code editor sidebar", "Layouts", "ctrl-cmd-e", None, ToggleFilesPanel),
    shortcut_def!("toggle_git", "Toggle Git & Changes companion panel", "Layouts", "ctrl-cmd-g", None, ToggleGitPanel),
    shortcut_def!("diff_keep_hunk", "Keep current agent diff hunk", "Diff Review", "cmd-y", Some("DiffReview"), DiffKeepHunk),
    shortcut_def!("diff_reject_hunk", "Reject current agent diff hunk", "Diff Review", "cmd-n", Some("DiffReview"), DiffRejectHunk),
    shortcut_def!("diff_next_hunk", "Next diff hunk", "Diff Review", "alt-down", Some("DiffReview"), DiffNextHunk),
    shortcut_def!("diff_prev_hunk", "Previous diff hunk", "Diff Review", "alt-up", Some("DiffReview"), DiffPrevHunk),
    shortcut_def!("command_palette", "Command palette", "Navigation", "cmd-k", None, ToggleCommandPalette),
    shortcut_def!("open_agent", "Open Coding Agent pane (Visual or CLI)", "Agent", "cmd-shift-a", None, OpenAgent),
    shortcut_def!("open_agent_history", "Agent session history", "Agent", "cmd-shift-h", None, OpenAgentHistory),
    shortcut_def!("open_browser", "Open Built-in Browser pane", "Workspace", "cmd-shift-b", None, OpenBrowser),
    shortcut_def!("pop_out_pip", "Float active pane on top (Picture-in-Picture)", "Panes", "alt-cmd-p", None, PopOutPaneToPip),
    shortcut_def!("secrets_vault", "Secrets Vault (encrypted passwords & keys)", "Workspace", "cmd-shift-v", None, ToggleSecretsVault),
    shortcut_def!("shared_memory", "Shared OMP Memory (synced across all agents)", "Agent", "cmd-shift-y", None, ToggleMemory),
    shortcut_def!("toggle_agent_interface", "Toggle Agent interface (Visual ⇄ CLI)", "Agent", "ctrl-cmd-a", None, ToggleAgentInterface),
    shortcut_def!("automations", "Automations & Workflows (Canvas + Calendar)", "Agent", "alt-cmd-a", None, ToggleAutomations),
    shortcut_def!("skills_marketplace", "Skills Marketplace (skills.sh)", "Agent", "cmd-shift-m", None, ToggleSkillsMarketplace),
    shortcut_def!("mcp_marketplace", "MCP Marketplace (Official Registry)", "Agent", "cmd-alt-m", None, ToggleMcpMarketplace),
    shortcut_def!("toggle_fold_work", "Toggle Fold Work in Agent", "Agent", "cmd-shift-f", None, ToggleFoldWork),
    shortcut_def!("usage_insights", "OMP Usage Insights", "Agent", "cmd-shift-u", None, ToggleUsageInsights),
    shortcut_def!("notifications", "Notification Center", "Notifications", "cmd-shift-n", None, ToggleNotifications),
    shortcut_def!("jump_latest_alert", "Jump to latest unread alert", "Notifications", "ctrl-cmd-n", None, JumpToLatestNotification),
    shortcut_def!("toggle_settings", "Settings", "Navigation", "cmd-,", None, ToggleSettings),
    shortcut_def!("new_tab", "New terminal tab", "Tabs", "cmd-t", None, NewTab),
    shortcut_def!("rename_tab", "Rename active tab", "Tabs", "cmd-shift-r", None, RenameTab),
    shortcut_def!("change_folder", "Change workspace base folder", "Tabs", "cmd-shift-o", None, ChangeFolder),
    shortcut_def!("close_tab", "Close active tab", "Tabs", "cmd-shift-w", None, CloseTab),
    shortcut_def!("next_tab", "Next tab", "Tabs", "cmd-shift-]", None, NextTab),
    shortcut_def!("prev_tab", "Previous tab", "Tabs", "cmd-shift-[", None, PrevTab),
    shortcut_def!("split_right", "Split pane right", "Panes", "cmd-d", None, SplitRight),
    shortcut_def!("split_down", "Split pane down", "Panes", "cmd-shift-d", None, SplitDown),
    shortcut_def!("close_pane", "Close active pane", "Panes", "cmd-w", None, ClosePane),
    shortcut_def!("toggle_maximize", "Maximize or restore pane / Deck tile", "Panes", "cmd-shift-enter", None, ToggleMaximizePane),
    shortcut_def!("rebalance_panes", "Rebalance split panes", "Panes", "ctrl-alt-cmd-=", None, RebalancePanes),
    shortcut_def!("focus_left", "Focus pane left", "Panes", "cmd-alt-left", None, FocusPaneLeft),
    shortcut_def!("focus_right", "Focus pane right", "Panes", "cmd-alt-right", None, FocusPaneRight),
    shortcut_def!("focus_up", "Focus pane up", "Panes", "cmd-alt-up", None, FocusPaneUp),
    shortcut_def!("focus_down", "Focus pane down", "Panes", "cmd-alt-down", None, FocusPaneDown),
    shortcut_def!("move_left", "Swap / move pane left", "Panes", "ctrl-alt-cmd-left", None, MovePaneLeft),
    shortcut_def!("move_right", "Swap / move pane right", "Panes", "ctrl-alt-cmd-right", None, MovePaneRight),
    shortcut_def!("move_up", "Swap / move pane up", "Panes", "ctrl-alt-cmd-up", None, MovePaneUp),
    shortcut_def!("move_down", "Swap / move pane down", "Panes", "ctrl-alt-cmd-down", None, MovePaneDown),
    shortcut_def!("toggle_find", "Find in terminal or agent", "Terminal", "cmd-f", Some("Terminal || AgentPane"), ToggleFind),
    shortcut_def!("copy_selection", "Copy terminal selection", "Terminal", "cmd-c", Some("Terminal"), CopySelection),
    shortcut_def!("paste_clipboard", "Paste into terminal", "Terminal", "cmd-v", Some("Terminal"), PasteClipboard),
    shortcut_def!("clear_terminal", "Clear terminal screen", "Terminal", "cmd-shift-k", Some("Terminal"), ClearTerminal),
    shortcut_def!("save_file", "Save active file in editor", "Editor", "cmd-s", None, SaveFile),
    shortcut_def!("zoom_in", "Zoom in", "View", "cmd-=", None, ZoomIn),
    shortcut_def!("zoom_out", "Zoom out", "View", "cmd--", None, ZoomOut),
    shortcut_def!("reset_zoom", "Reset zoom", "View", "cmd-0", None, ResetZoom),
    shortcut_def!("quit", "Quit TermEmu", "App", "cmd-q", None, Quit),
];

/// Returns the active binding spec for a `ShortcutDef`, honoring user overrides.
pub fn effective_binding<'a>(
    def: &'a ShortcutDef,
    overrides: &'a HashMap<String, String>,
) -> &'a str {
    overrides
        .get(def.id)
        .map(String::as_str)
        .unwrap_or(def.default_binding)
}

/// Formats a GPUI binding spec (e.g. `"ctrl-alt-cmd-left"`) as clean macOS key glyphs (`"⌃⌥⌘←"`).
pub fn format_keystroke_display(spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return "Unbound".to_string();
    }
    let parts: Vec<&str> = trimmed.split('-').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return "Unbound".to_string();
    }
    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key_part = "";

    // Note: handle `"cmd--"` (dash key) cleanly!
    if trimmed.ends_with("--") {
        key_part = "-";
        for &p in &parts {
            match p {
                "ctrl" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                "cmd" => cmd = true,
                _ => {}
            }
        }
    } else {
        for (idx, &p) in parts.iter().enumerate() {
            if idx + 1 == parts.len() {
                key_part = p;
            } else {
                match p {
                    "ctrl" => ctrl = true,
                    "alt" => alt = true,
                    "shift" => shift = true,
                    "cmd" => cmd = true,
                    _ => key_part = p,
                }
            }
        }
    }

    let mut out = String::new();
    if ctrl {
        out.push('⌃');
    }
    if alt {
        out.push('⌥');
    }
    if shift {
        out.push('⇧');
    }
    if cmd {
        out.push('⌘');
    }
    let key_glyph = match key_part {
        "enter" => "↵".to_string(),
        "backspace" => "⌫".to_string(),
        "delete" => "⌦".to_string(),
        "escape" => "⎋".to_string(),
        "tab" => "⇥".to_string(),
        "space" => "Space".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "pageup" => "PgUp".to_string(),
        "pagedown" => "PgDn".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        other => other.to_ascii_uppercase(),
    };
    out.push_str(&key_glyph);
    out
}

/// Converts a live GPUI `Keystroke` captured in Settings → Keyboard into a canonical
/// GPUI binding string (e.g. `"cmd-shift-r"`). Returns `None` for bare modifier presses.
pub fn keystroke_to_binding_spec(ks: &Keystroke) -> Option<String> {
    let key = ks.key.as_str();
    if key.is_empty()
        || matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "cmd" | "meta" | "super" | "capslock"
        )
    {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if ks.modifiers.control {
        parts.push("ctrl");
    }
    if ks.modifiers.alt {
        parts.push("alt");
    }
    if ks.modifiers.shift {
        parts.push("shift");
    }
    if ks.modifiers.platform {
        parts.push("cmd");
    }
    parts.push(key);
    Some(parts.join("-"))
}

pub fn shortcut_display_for(id: &str, overrides: &HashMap<String, String>) -> Option<String> {
    let def = SHORTCUT_DEFS.iter().find(|d| d.id == id)?;
    let spec = effective_binding(def, overrides);
    if spec.trim().is_empty() {
        None
    } else {
        Some(format_keystroke_display(spec))
    }
}

/// Clears and re-registers all GPUI keybindings live with user overrides applied,
/// preserving every built-in `gpui_kit` component binding (Editor/Input Backspace, Delete,
/// Enter, arrows, Undo/Redo, Copy/Paste, Search, Dialog, Select, etc.).
pub fn register_keybindings_with_overrides(overrides: &HashMap<String, String>, cx: &mut App) {
    cx.clear_key_bindings();
    if cx.has_global::<BaseKitKeybindings>() {
        let base = cx.global::<BaseKitKeybindings>().0.clone();
        cx.bind_keys(base);
    }
    let mut bindings: Vec<KeyBinding> = Vec::with_capacity(SHORTCUT_DEFS.len() + 14);

    // Core fixed navigation & palette keybindings
    bindings.extend([
        KeyBinding::new("cmd-1", SelectTab1, None),
        KeyBinding::new("cmd-2", SelectTab2, None),
        KeyBinding::new("cmd-3", SelectTab3, None),
        KeyBinding::new("cmd-4", SelectTab4, None),
        KeyBinding::new("cmd-5", SelectTab5, None),
        KeyBinding::new("cmd-6", SelectTab6, None),
        KeyBinding::new("cmd-7", SelectTab7, None),
        KeyBinding::new("cmd-8", SelectTab8, None),
        KeyBinding::new("cmd-9", SelectTab9, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd-shift-=", ZoomIn, None),
        KeyBinding::new("cmd-_", ZoomOut, None),
        KeyBinding::new("cmd-shift--", ZoomOut, None),
        KeyBinding::new("tab", PaletteNextFilter, Some("CommandPalette")),
        KeyBinding::new("shift-tab", PalettePrevFilter, Some("CommandPalette")),
        // Terminal owns Tab/Shift-Tab so `Root`'s global focus traversal never steals
        // completion/menu cycling from the PTY.
        KeyBinding::new("tab", TerminalTab, Some("Terminal")),
        KeyBinding::new("shift-tab", TerminalBackTab, Some("Terminal")),
        // Agent composer intercepts Tab/Shift-Tab/Up/Down when slash completion is open,
        // and propagates to `Input` / `Root` otherwise.
        KeyBinding::new("tab", AgentComposerTab, Some("AgentComposer > Input")),
        KeyBinding::new(
            "shift-tab",
            AgentComposerBackTab,
            Some("AgentComposer > Input"),
        ),
        KeyBinding::new("up", AgentComposerUp, Some("AgentComposer > Input")),
        KeyBinding::new("down", AgentComposerDown, Some("AgentComposer > Input")),
    ]);

    for def in SHORTCUT_DEFS {
        let spec = effective_binding(def, overrides).trim();
        if spec.is_empty() {
            continue;
        }
        let predicate = def
            .context
            .and_then(|ctx| KeyBindingContextPredicate::parse(ctx).ok())
            .map(Rc::new);
        if let Ok(binding) = KeyBinding::load(spec, (def.make_action)(), predicate, false, None, cx)
        {
            bindings.push(binding);
        } else if let Ok(fallback) = KeyBinding::load(
            def.default_binding,
            (def.make_action)(),
            def.context
                .and_then(|ctx| KeyBindingContextPredicate::parse(ctx).ok())
                .map(Rc::new),
            false,
            None,
            cx,
        ) {
            bindings.push(fallback);
        }
    }

    cx.bind_keys(bindings);
}

pub fn register_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "TermEmu".into(),
            items: vec![
                MenuItem::action("Settings…", ToggleSettings),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Quit TermEmu", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "Shell".into(),
            items: vec![
                MenuItem::action("New Tab", NewTab),
                MenuItem::action("Rename Tab…", RenameTab),
                MenuItem::action("Change Folder…", ChangeFolder),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::action("Rebalance Splits", RebalancePanes),
                MenuItem::separator(),
                MenuItem::action("Save File", SaveFile),
                MenuItem::separator(),
                MenuItem::action("Close Pane", ClosePane),
                MenuItem::action("Close Tab", CloseTab),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Cycle Layout", CycleLayout),
                MenuItem::action("Toggle Rail Sidebar", ToggleRail),
                MenuItem::action("Theme Picker…", OpenThemePicker),
                MenuItem::action("Toggle Files & Viewer", ToggleFilesPanel),
                MenuItem::action("Open Coding Agent", OpenAgent),
                MenuItem::action("Agent Session History…", OpenAgentHistory),
                MenuItem::action("Toggle Fold Work", ToggleFoldWork),
                MenuItem::action("Toggle Agent Mode (Visual ⇄ CLI)", ToggleAgentInterface),
                MenuItem::action("Automations & Workflows", ToggleAutomations),
                MenuItem::action("Skills Marketplace…", ToggleSkillsMarketplace),
                MenuItem::action("MCP Marketplace…", ToggleMcpMarketplace),
                MenuItem::action("OMP Usage Insights", ToggleUsageInsights),
                MenuItem::action("Command Palette", ToggleCommandPalette),
                MenuItem::action("Notification Center", ToggleNotifications),
                MenuItem::action("Jump to Latest Alert", JumpToLatestNotification),
                MenuItem::action("Toggle Do Not Disturb", ToggleDoNotDisturb),
                MenuItem::separator(),
                MenuItem::action("Find in Terminal", ToggleFind),
                MenuItem::action("Maximize Pane", ToggleMaximizePane),
                MenuItem::separator(),
                MenuItem::action("Zoom In", ZoomIn),
                MenuItem::action("Zoom Out", ZoomOut),
                MenuItem::action("Reset Zoom", ResetZoom),
            ],
            disabled: false,
        },
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn shortcut_defs_have_unique_ids_and_valid_defaults() {
        let mut seen = HashSet::new();
        for def in SHORTCUT_DEFS {
            assert!(seen.insert(def.id), "duplicate shortcut id: {}", def.id);
            assert!(
                !def.default_binding.trim().is_empty(),
                "empty default binding for {}",
                def.id
            );
            assert!(!format_keystroke_display(def.default_binding).is_empty());
        }
    }

    #[test]
    fn formats_macos_keystrokes_including_dash_and_arrows() {
        assert_eq!(format_keystroke_display("cmd-k"), "⌘K");
        assert_eq!(format_keystroke_display("cmd-shift-r"), "⇧⌘R");
        assert_eq!(format_keystroke_display("ctrl-alt-cmd-left"), "⌃⌥⌘←");
        assert_eq!(format_keystroke_display("cmd--"), "⌘-");
        assert_eq!(format_keystroke_display("cmd-shift-enter"), "⇧⌘↵");
        assert_eq!(format_keystroke_display(""), "Unbound");
    }

    #[test]
    fn effective_binding_prefers_override_and_allows_unbinding() {
        let mut overrides = HashMap::new();
        overrides.insert("new_tab".to_string(), "cmd-shift-t".to_string());
        overrides.insert("close_tab".to_string(), String::new());
        assert_eq!(
            shortcut_display_for("new_tab", &overrides).as_deref(),
            Some("⇧⌘T")
        );
        assert_eq!(shortcut_display_for("close_tab", &overrides), None);
        assert_eq!(
            shortcut_display_for("split_right", &overrides).as_deref(),
            Some("⌘D")
        );
    }
}
