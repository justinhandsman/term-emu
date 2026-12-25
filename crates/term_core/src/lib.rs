pub mod files;
pub mod input;
pub mod osc;
pub mod selection;
pub mod settings;
pub mod split_tree;
pub mod terminal;
pub mod updater;
pub mod workspace;

pub use files::{
    FileEntry, FileViewerContent, collect_git_modified_paths, language_for_extension,
    list_directory, load_file_for_viewer,
};
pub use input::{
    KeyInput, KeyModifiers, MouseAction, MouseButton, encode_key, encode_mouse, encode_paste,
    should_report_mouse,
};
pub use osc::{OscEvent, OscScanner, SessionKind, classify_session};
pub use selection::{auto_scroll_delta, pixel_to_grid_point};
pub use settings::{
    AppSettings, AppearanceMode, BellBehavior, CloseOnExit, ColorAdjustments, CursorStyleSetting,
    DEFAULT_APP_ZOOM, LayoutMode, MAX_APP_ZOOM, MIN_APP_ZOOM, UiDensity, WindowMaterial,
    default_settings_path, load_settings, save_settings,
};
pub use split_tree::{
    Direction, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO, PaneDropZone, PaneId, Rect, RemoveResult,
    SplitAxis, SplitId, SplitNode,
};
pub use terminal::{
    RenderCell, RenderCursor, RenderRow, SearchMatch, TerminalEngine, TerminalNotification,
    TerminalSnapshot, TerminalSpawnConfig, now_unix_ms, should_report_output_activity,
};
pub use updater::{
    CURRENT_VERSION, GITHUB_REPO, ReleaseInfo, check_for_update, download_and_install_update,
    is_newer_version, parse_release_json, parse_semver, schedule_relaunch,
};
pub use workspace::{PaneInfo, PaneKind, TabId, TerminalTab, WorkspaceState};
