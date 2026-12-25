use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, actions};

actions!(
    term_emu,
    [
        /// Create a new terminal tab in the active Workspace.
        NewTab,
        /// Open a native Emu coding agent pane in the active tab.
        NewAgentPane,
        /// Open a live Git Diff review pane in the active tab.
        OpenDiffPane,
        /// Open a File Explorer & code preview pane in the active tab.
        OpenFileExplorerPane,
        /// Focus the worktree list in the Git panel.
        OpenWorktreesPane,
        /// Toggle the Git panel.
        OpenScmPane,
        /// Open the native GPUI Code Editor pane.
        OpenCodeEditorPane,
        /// Open the Ripgrep Project Search pane.
        OpenProjectSearchPane,
        /// Close the focused split pane (or tab if it is the last pane).
        ClosePane,
        /// Close the active tab and all of its panes.
        CloseTab,
        /// Split the focused pane horizontally (left | right).
        SplitRight,
        /// Split the focused pane vertically (top / bottom).
        SplitDown,
        /// Toggle maximizing the focused pane within the active tab.
        ToggleMaximizePane,
        /// Switch to the next tab in the active Space.
        NextTab,
        /// Switch to the previous tab in the active Space.
        PrevTab,
        /// Switch to the most recently used tab (MRU swap).
        MruSwitchTab,
        /// Move keyboard focus to the pane on the left.
        FocusPaneLeft,
        /// Move keyboard focus to the pane on the right.
        FocusPaneRight,
        /// Move keyboard focus to the pane above.
        FocusPaneUp,
        /// Move keyboard focus to the pane below.
        FocusPaneDown,
        /// Swap the focused pane with the neighbor on the left.
        SwapPaneLeft,
        /// Swap the focused pane with the neighbor on the right.
        SwapPaneRight,
        /// Swap the focused pane with the neighbor above.
        SwapPaneUp,
        /// Swap the focused pane with the neighbor below.
        SwapPaneDown,
        /// Switch to tab 1 in the active Space.
        SelectTab1,
        /// Switch to tab 2 in the active Space.
        SelectTab2,
        /// Switch to tab 3 in the active Space.
        SelectTab3,
        /// Switch to tab 4 in the active Space.
        SelectTab4,
        /// Switch to tab 5 in the active Space.
        SelectTab5,
        /// Switch to tab 6 in the active Space.
        SelectTab6,
        /// Switch to tab 7 in the active Space.
        SelectTab7,
        /// Switch to tab 8 in the active Space.
        SelectTab8,
        /// Switch to tab 9 in the active Space.
        SelectTab9,
        /// Switch to the previous Space.
        PrevSpace,
        /// Switch to the next Space.
        NextSpace,
        /// Open the New Space creation modal.
        NewSpace,
        /// Show or hide the Spaces & Tabs sidebar.
        ToggleSidebar,
        /// Open or close the inline Find bar in the focused terminal.
        ToggleFind,
        /// Jump to the next search match in the focused terminal.
        FindNext,
        /// Jump to the previous search match in the focused terminal.
        FindPrevious,
        /// Open or close the Command Palette.
        ToggleCommandPalette,
        /// Open or close the Appearance & Terminal Settings popover.
        ToggleSettings,
        /// Open or close the Activity & Notifications popover.
        ToggleNotifications,
        /// Toggle the floating Dev Diagnostics HUD overlay.
        ToggleDevHud,
        /// Copy the current selection to the system clipboard.
        Copy,
        /// Cut the current text selection to the system clipboard.
        Cut,
        /// Paste text from the system clipboard.
        Paste,
        /// Select all content in the focused terminal or text field.
        SelectAll,
        /// Increase full application zoom level.
        ZoomIn,
        /// Decrease full application zoom level.
        ZoomOut,
        /// Reset full application zoom level to 100%.
        ResetZoom,
        /// Clear scrollback history in the focused terminal.
        ClearScrollback,
        /// Dismiss the active overlay, find bar, or input mode.
        Cancel,
        /// Check GitHub for a new macOS release.
        CheckForUpdates,
        /// Quit term-emu and persist workspace state.
        Quit,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        // Workspace & layout (guarded with !TextInput on destructive/nav chords so typing never leaks)
        KeyBinding::new("cmd-t", NewTab, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-shift-a", NewAgentPane, Some("Workspace")),
        KeyBinding::new("cmd-shift-g", OpenDiffPane, Some("Workspace")),
        KeyBinding::new("cmd-shift-e", OpenFileExplorerPane, Some("Workspace")),
        KeyBinding::new("cmd-shift-b", OpenWorktreesPane, Some("Workspace")),
        KeyBinding::new("cmd-shift-s", OpenScmPane, Some("Workspace")),
        KeyBinding::new("cmd-shift-c", OpenCodeEditorPane, Some("Workspace")),
        KeyBinding::new("cmd-shift-f", OpenProjectSearchPane, Some("Workspace")),
        KeyBinding::new("cmd-w", ClosePane, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-shift-w", CloseTab, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-d", SplitRight, Some("Workspace && !TextInput")),
        KeyBinding::new("cmd-shift-d", SplitDown, Some("Workspace && !TextInput")),
        KeyBinding::new(
            "cmd-shift-enter",
            ToggleMaximizePane,
            Some("Workspace && !TextInput"),
        ),
        KeyBinding::new("cmd-alt-left", FocusPaneLeft, Some("Workspace")),
        KeyBinding::new("cmd-alt-right", FocusPaneRight, Some("Workspace")),
        KeyBinding::new("cmd-alt-up", FocusPaneUp, Some("Workspace")),
        KeyBinding::new("cmd-alt-down", FocusPaneDown, Some("Workspace")),
        KeyBinding::new("cmd-alt-shift-left", SwapPaneLeft, Some("Workspace")),
        KeyBinding::new("cmd-alt-shift-right", SwapPaneRight, Some("Workspace")),
        KeyBinding::new("cmd-alt-shift-up", SwapPaneUp, Some("Workspace")),
        KeyBinding::new("cmd-alt-shift-down", SwapPaneDown, Some("Workspace")),
        KeyBinding::new(
            "cmd-1",
            SelectTab1,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-2",
            SelectTab2,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-3",
            SelectTab3,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-4",
            SelectTab4,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-5",
            SelectTab5,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-6",
            SelectTab6,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-7",
            SelectTab7,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-8",
            SelectTab8,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new(
            "cmd-9",
            SelectTab9,
            Some("Workspace && !TextInput && !Overlay"),
        ),
        KeyBinding::new("cmd-shift-[", PrevTab, Some("Workspace")),
        KeyBinding::new("cmd-{", PrevTab, Some("Workspace")),
        KeyBinding::new("cmd-shift-]", NextTab, Some("Workspace")),
        KeyBinding::new("cmd-}", NextTab, Some("Workspace")),
        KeyBinding::new("ctrl-tab", MruSwitchTab, Some("Workspace")),
        KeyBinding::new("cmd-alt-[", PrevSpace, Some("Workspace")),
        KeyBinding::new("cmd-alt-]", NextSpace, Some("Workspace")),
        KeyBinding::new("cmd-n", NewSpace, Some("Workspace")),
        KeyBinding::new("cmd-b", ToggleSidebar, Some("Workspace")),
        KeyBinding::new("cmd-f", ToggleFind, Some("Workspace")),
        KeyBinding::new("cmd-g", FindNext, Some("TerminalFind")),
        KeyBinding::new("cmd-shift-g", FindPrevious, Some("TerminalFind")),
        KeyBinding::new("cmd-k", ToggleCommandPalette, Some("Workspace")),
        KeyBinding::new("cmd-p", ToggleCommandPalette, Some("Workspace")),
        KeyBinding::new("cmd-,", ToggleSettings, Some("Workspace")),
        KeyBinding::new("cmd-shift-n", ToggleNotifications, Some("Workspace")),
        KeyBinding::new("cmd-alt-shift-d", ToggleDevHud, Some("Workspace")),
        KeyBinding::new("cmd-=", ZoomIn, Some("Workspace")),
        KeyBinding::new("cmd-+", ZoomIn, Some("Workspace")),
        KeyBinding::new("cmd-shift-=", ZoomIn, Some("Workspace")),
        KeyBinding::new("cmd--", ZoomOut, Some("Workspace")),
        KeyBinding::new("cmd-0", ResetZoom, Some("Workspace")),
        KeyBinding::new("escape", Cancel, Some("Overlay")),
        KeyBinding::new("cmd-q", Quit, None),
        // Terminal actions
        KeyBinding::new("cmd-c", Copy, Some("Terminal")),
        KeyBinding::new("cmd-v", Paste, Some("Terminal")),
        KeyBinding::new("cmd-a", SelectAll, Some("Terminal")),
        KeyBinding::new("cmd-shift-k", ClearScrollback, Some("Terminal")),
        // TextInput actions (Filter tabs, Rename tab, Command Palette, New Space, Find bar)
        KeyBinding::new("cmd-c", Copy, Some("TextInput")),
        KeyBinding::new("cmd-x", Cut, Some("TextInput")),
        KeyBinding::new("cmd-v", Paste, Some("TextInput")),
        KeyBinding::new("cmd-a", SelectAll, Some("TextInput")),
    ]);
}

pub struct KeybindingDoc {
    pub group: &'static str,
    pub label: &'static str,
    pub shortcut: &'static str,
}

pub const KEYBINDING_DOCS: &[KeybindingDoc] = &[
    // Tabs & Workspaces
    KeybindingDoc { group: "Tabs & Workspaces", label: "New Terminal Tab", shortcut: "⌘T" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "Close Active Tab", shortcut: "⌘⇧W" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "Switch to Tab 1–9", shortcut: "⌘1…9" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "Previous / Next Tab", shortcut: "⌘⇧[ / ⌘⇧]" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "Recent Tab (MRU Switch)", shortcut: "⌃Tab" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "New Workspace", shortcut: "⌘N" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "Previous / Next Workspace", shortcut: "⌘⌥[ / ⌘⌥]" },
    KeybindingDoc { group: "Tabs & Workspaces", label: "Toggle Sidebar", shortcut: "⌘B" },
    // Panes & Tools
    KeybindingDoc { group: "Panes & Tools", label: "New Emu Pane", shortcut: "⌘⇧A" },
    KeybindingDoc { group: "Panes & Tools", label: "Exit Emu to Terminal", shortcut: "⌃C" },
    KeybindingDoc { group: "Panes & Tools", label: "Open Code Editor", shortcut: "⌘⇧C" },
    KeybindingDoc { group: "Panes & Tools", label: "Toggle File Explorer", shortcut: "⌘⇧E" },
    KeybindingDoc { group: "Panes & Tools", label: "Toggle Project Search", shortcut: "⌘⇧F" },
    KeybindingDoc { group: "Panes & Tools", label: "Toggle Git Panel", shortcut: "⌘⇧S" },
    KeybindingDoc { group: "Panes & Tools", label: "Open Git Diff", shortcut: "⌘⇧G" },
    KeybindingDoc { group: "Panes & Tools", label: "Focus Git Worktrees", shortcut: "⌘⇧B" },
    KeybindingDoc { group: "Panes & Tools", label: "Split Right (Horizontal)", shortcut: "⌘D" },
    KeybindingDoc { group: "Panes & Tools", label: "Split Down (Vertical)", shortcut: "⌘⇧D" },
    KeybindingDoc { group: "Panes & Tools", label: "Toggle Maximize Pane", shortcut: "⌘⇧↵" },
    KeybindingDoc { group: "Panes & Tools", label: "Close Focused Pane", shortcut: "⌘W" },
    KeybindingDoc { group: "Panes & Tools", label: "Focus Neighbor Pane", shortcut: "⌘⌥←/→/↑/↓" },
    KeybindingDoc { group: "Panes & Tools", label: "Swap Pane with Neighbor", shortcut: "⌘⌥⇧←/→/↑/↓" },
    // Terminal & Find
    KeybindingDoc { group: "Terminal & Find", label: "Find in Terminal", shortcut: "⌘F" },
    KeybindingDoc { group: "Terminal & Find", label: "Next / Previous Match", shortcut: "⌘G / ⌘⇧G" },
    KeybindingDoc { group: "Terminal & Find", label: "Copy / Paste", shortcut: "⌘C / ⌘V" },
    KeybindingDoc { group: "Terminal & Find", label: "Select All", shortcut: "⌘A" },
    KeybindingDoc { group: "Terminal & Find", label: "Clear Scrollback", shortcut: "⌘⇧K" },
    KeybindingDoc { group: "Terminal & Find", label: "Block Selection", shortcut: "⌥ + Drag" },
    KeybindingDoc { group: "Terminal & Find", label: "Bypass TUI Mouse Reporting", shortcut: "⇧ + Drag" },
    // Workspace & App
    KeybindingDoc { group: "Workspace & App", label: "Command Palette", shortcut: "⌘K / ⌘P" },
    KeybindingDoc { group: "Workspace & App", label: "Settings Studio", shortcut: "⌘," },
    KeybindingDoc { group: "Workspace & App", label: "Activity & Notifications", shortcut: "⌘⇧N" },
    KeybindingDoc { group: "Workspace & App", label: "Toggle Dev Diagnostics HUD", shortcut: "⌘⌥⇧D" },
    KeybindingDoc { group: "Workspace & App", label: "App Zoom In / Out / Reset", shortcut: "⌘+ / ⌘- / ⌘0" },
    KeybindingDoc { group: "Workspace & App", label: "Quit term-emu", shortcut: "⌘Q" },
];

pub fn register_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "term-emu".into(),
            items: vec![
                MenuItem::action("Settings...", ToggleSettings),
                #[cfg(target_os = "macos")]
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Quit term-emu", Quit),
            ],
            disabled: false,
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Terminal Tab", NewTab),
                MenuItem::action("New Emu Pane", NewAgentPane),
                MenuItem::action("Open Code Editor", OpenCodeEditorPane),
                MenuItem::action("Toggle File Explorer", OpenFileExplorerPane),
                MenuItem::action("Toggle Project Search", OpenProjectSearchPane),
                MenuItem::action("Toggle Git Panel", OpenScmPane),
                MenuItem::action("Open Git Diff", OpenDiffPane),
                MenuItem::action("Focus Git Worktrees", OpenWorktreesPane),
                MenuItem::action("New Workspace...", NewSpace),
                MenuItem::separator(),
                MenuItem::action("Split Right", SplitRight),
                MenuItem::action("Split Down", SplitDown),
                MenuItem::separator(),
                MenuItem::action("Close Pane", ClosePane),
                MenuItem::action("Close Tab", CloseTab),
            ],
            disabled: false,
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find in Terminal...", ToggleFind),
                MenuItem::action("Clear Scrollback", ClearScrollback),
            ],
            disabled: false,
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::action("Toggle Maximize Pane", ToggleMaximizePane),
                MenuItem::action("Previous Tab", PrevTab),
                MenuItem::action("Next Tab", NextTab),
                MenuItem::action("Recent Tab (MRU)", MruSwitchTab),
                MenuItem::action("Command Palette...", ToggleCommandPalette),
                MenuItem::action("Activity & Notifications", ToggleNotifications),
                MenuItem::action("Toggle Dev Diagnostics HUD", ToggleDevHud),
                MenuItem::separator(),
                MenuItem::action("Zoom In", ZoomIn),
                MenuItem::action("Zoom Out", ZoomOut),
                MenuItem::action("Reset Zoom", ResetZoom),
            ],
            disabled: false,
        },
    ]);
}
