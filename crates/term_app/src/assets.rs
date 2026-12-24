use anyhow::Result;
use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

/// Built-in monochrome SVG icon asset source (2x rasterized via GPUI's resvg alpha mask).
pub struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let svg: Option<&'static str> = match path {
            "icons/sidebar.svg" => Some(ICON_SIDEBAR),
            "icons/workspace.svg" => Some(ICON_WORKSPACE),
            "icons/git-branch.svg" => Some(ICON_GIT_BRANCH),
            "icons/plus.svg" => Some(ICON_PLUS),
            "icons/minus.svg" => Some(ICON_MINUS),
            "icons/new-tab.svg" => Some(ICON_NEW_TAB),
            "icons/split-horizontal.svg" => Some(ICON_SPLIT_HORIZONTAL),
            "icons/split-vertical.svg" => Some(ICON_SPLIT_VERTICAL),
            "icons/search.svg" => Some(ICON_SEARCH),
            "icons/slash.svg" => Some(ICON_SLASH),
            "icons/settings.svg" => Some(ICON_SETTINGS),
            "icons/bell.svg" => Some(ICON_BELL),
            "icons/chevron-right.svg" => Some(ICON_CHEVRON_RIGHT),
            "icons/chevron-down.svg" => Some(ICON_CHEVRON_DOWN),
            "icons/chevron-up.svg" => Some(ICON_CHEVRON_UP),
            "icons/close.svg" => Some(ICON_CLOSE),
            "icons/terminal.svg" => Some(ICON_TERMINAL),
            "icons/sparkles.svg" => Some(ICON_SPARKLES),
            "icons/code.svg" => Some(ICON_CODE),
            "icons/server.svg" => Some(ICON_SERVER),
            "icons/folder.svg" => Some(ICON_FOLDER),
            "icons/grip.svg" => Some(ICON_GRIP),
            "icons/command.svg" => Some(ICON_COMMAND),
            "icons/check.svg" => Some(ICON_CHECK),
            "icons/palette.svg" => Some(ICON_PALETTE),
            "icons/typography.svg" => Some(ICON_TYPOGRAPHY),
            "icons/sliders.svg" => Some(ICON_SLIDERS),
            "icons/keyboard.svg" => Some(ICON_KEYBOARD),
            "icons/rotate-ccw.svg" => Some(ICON_ROTATE_CCW),
            "icons/external-link.svg" => Some(ICON_EXTERNAL_LINK),
            "icons/bot.svg" => Some(ICON_BOT),
            "icons/file-diff.svg" => Some(ICON_FILE_DIFF),
            "icons/send.svg" => Some(ICON_SEND),
            "icons/stop.svg" => Some(ICON_STOP),
            "icons/refresh.svg" => Some(ICON_REFRESH),
            "icons/wrench.svg" => Some(ICON_WRENCH),
            "icons/brain.svg" => Some(ICON_BRAIN),
            "icons/copy.svg" => Some(ICON_COPY),
            "icons/lightbulb.svg" => Some(ICON_LIGHTBULB),
            "icons/arrow-up.svg" => Some(ICON_ARROW_UP),
            "icons/file-text.svg" => Some(ICON_FILE_TEXT),
            "icons/pi.svg" => Some(ICON_PI),
            "icons/asterisk.svg" => Some(ICON_ASTERISK),
            "icons/folder-tree.svg" => Some(ICON_FOLDER_TREE),
            "icons/kanban.svg" => Some(ICON_KANBAN),
            "icons/play.svg" => Some(ICON_PLAY),
            "icons/eye.svg" => Some(ICON_EYE),
            "icons/trash.svg" => Some(ICON_TRASH),
            "icons/chevron-left.svg" => Some(ICON_CHEVRON_LEFT),
            "icons/layout-grid.svg" => Some(ICON_LAYOUT_GRID),
            "icons/book-open.svg" => Some(ICON_BOOK_OPEN),
            "icons/puzzle.svg" => Some(ICON_PUZZLE),
            "icons/sun.svg" => Some(ICON_SUN),
            "icons/moon.svg" => Some(ICON_MOON),
            "icons/globe.svg" => Some(ICON_GLOBE),
            "icons/git-commit.svg" => Some(ICON_GIT_COMMIT),
            "icons/inbox.svg" => Some(ICON_INBOX),
            "icons/zap.svg" => Some(ICON_ZAP),
            "icons/provider-anthropic.svg" => Some(ICON_PROVIDER_ANTHROPIC),
            "icons/provider-openai.svg" => Some(ICON_PROVIDER_OPENAI),
            "icons/provider-codex.svg" => Some(ICON_PROVIDER_CODEX),
            "icons/provider-google.svg" => Some(ICON_PROVIDER_GOOGLE),
            "icons/provider-deepseek.svg" => Some(ICON_PROVIDER_DEEPSEEK),
            "icons/provider-xai.svg" => Some(ICON_PROVIDER_XAI),
            "icons/provider-copilot.svg" => Some(ICON_PROVIDER_COPILOT),
            "icons/provider-bedrock.svg" => Some(ICON_PROVIDER_BEDROCK),
            "icons/provider-openrouter.svg" => Some(ICON_PROVIDER_OPENROUTER),
            "icons/provider-ollama.svg" => Some(ICON_PROVIDER_OLLAMA),
            "icons/provider-mistral.svg" => Some(ICON_PROVIDER_MISTRAL),
            "icons/provider-moonshot.svg" => Some(ICON_PROVIDER_MOONSHOT),
            "icons/provider-generic.svg" => Some(ICON_PROVIDER_GENERIC),
            _ => None,
        };
        Ok(svg.map(|data| Cow::Borrowed(data.as_bytes())))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        if path.is_empty() || path == "icons" {
            Ok(vec![
                "icons/sidebar.svg".into(),
                "icons/workspace.svg".into(),
                "icons/git-branch.svg".into(),
                "icons/plus.svg".into(),
                "icons/minus.svg".into(),
                "icons/new-tab.svg".into(),
                "icons/split-horizontal.svg".into(),
                "icons/split-vertical.svg".into(),
                "icons/search.svg".into(),
                "icons/slash.svg".into(),
                "icons/settings.svg".into(),
                "icons/bell.svg".into(),
                "icons/chevron-right.svg".into(),
                "icons/chevron-down.svg".into(),
                "icons/chevron-up.svg".into(),
                "icons/close.svg".into(),
                "icons/terminal.svg".into(),
                "icons/sparkles.svg".into(),
                "icons/code.svg".into(),
                "icons/server.svg".into(),
                "icons/folder.svg".into(),
                "icons/grip.svg".into(),
                "icons/command.svg".into(),
                "icons/check.svg".into(),
                "icons/palette.svg".into(),
                "icons/typography.svg".into(),
                "icons/sliders.svg".into(),
                "icons/keyboard.svg".into(),
                "icons/rotate-ccw.svg".into(),
                "icons/external-link.svg".into(),
                "icons/bot.svg".into(),
                "icons/file-diff.svg".into(),
                "icons/send.svg".into(),
                "icons/stop.svg".into(),
                "icons/refresh.svg".into(),
                "icons/wrench.svg".into(),
                "icons/brain.svg".into(),
                "icons/copy.svg".into(),
                "icons/lightbulb.svg".into(),
                "icons/arrow-up.svg".into(),
                "icons/file-text.svg".into(),
                "icons/pi.svg".into(),
                "icons/asterisk.svg".into(),
                "icons/folder-tree.svg".into(),
                "icons/kanban.svg".into(),
                "icons/play.svg".into(),
                "icons/eye.svg".into(),
                "icons/trash.svg".into(),
                "icons/chevron-left.svg".into(),
                "icons/layout-grid.svg".into(),
                "icons/book-open.svg".into(),
                "icons/puzzle.svg".into(),
                "icons/sun.svg".into(),
                "icons/moon.svg".into(),
                "icons/globe.svg".into(),
                "icons/git-commit.svg".into(),
                "icons/inbox.svg".into(),
                "icons/zap.svg".into(),
                "icons/provider-anthropic.svg".into(),
                "icons/provider-openai.svg".into(),
                "icons/provider-codex.svg".into(),
                "icons/provider-google.svg".into(),
                "icons/provider-deepseek.svg".into(),
                "icons/provider-xai.svg".into(),
                "icons/provider-copilot.svg".into(),
                "icons/provider-bedrock.svg".into(),
                "icons/provider-openrouter.svg".into(),
                "icons/provider-ollama.svg".into(),
                "icons/provider-mistral.svg".into(),
                "icons/provider-moonshot.svg".into(),
                "icons/provider-generic.svg".into(),
            ])
        } else {
            Ok(Vec::new())
        }
    }
}

const ICON_SIDEBAR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2.5" width="12" height="11" rx="2"/><line x1="6" y1="2.5" x2="6" y2="13.5"/></svg>"##;

const ICON_WORKSPACE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="4.5" width="11.6" height="9" rx="2"/><path d="M5.5 4.5V3.5C5.5 2.8 6.1 2.2 6.8 2.2H9.2C9.9 2.2 10.5 2.8 10.5 3.5V4.5"/></svg>"##;

const ICON_GIT_BRANCH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><circle cx="4.5" cy="3.5" r="1.5"/><circle cx="4.5" cy="12.5" r="1.5"/><circle cx="11.5" cy="5.5" r="1.5"/><line x1="4.5" y1="5" x2="4.5" y2="11"/><path d="M11.5 7C11.5 9.5 9.5 11 4.5 11"/></svg>"##;

const ICON_PLUS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round"><line x1="8" y1="3.2" x2="8" y2="12.8"/><line x1="3.2" y1="8" x2="12.8" y2="8"/></svg>"##;

const ICON_MINUS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round"><line x1="3.5" y1="8" x2="12.5" y2="8"/></svg>"##;

const ICON_NEW_TAB: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="4.5" y="4.5" width="9" height="9" rx="1.8"/><path d="M11.2 4.5V3.4C11.2 2.7 10.6 2.2 9.9 2.2H3.6C2.9 2.2 2.3 2.8 2.3 3.5V9.8C2.3 10.5 2.8 11.1 3.5 11.1H4.5"/></svg>"##;

const ICON_SPLIT_HORIZONTAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="2.6" width="11.6" height="10.8" rx="2"/><line x1="8" y1="2.6" x2="8" y2="13.4"/></svg>"##;

const ICON_SPLIT_VERTICAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="2.6" width="11.6" height="10.8" rx="2"/><line x1="2.2" y1="8" x2="13.8" y2="8"/></svg>"##;

const ICON_SEARCH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="7.1" cy="7.1" r="4.3"/><line x1="10.3" y1="10.3" x2="13.5" y2="13.5"/></svg>"##;

const ICON_SLASH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round"><line x1="10.4" y1="2.8" x2="5.6" y2="13.2"/></svg>"##;

const ICON_SETTINGS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="2.2"/><path d="M8 2.2V3.5M8 12.5V13.8M3.9 3.9L4.8 4.8M11.2 11.2L12.1 12.1M2.2 8H3.5M12.5 8H13.8M3.9 12.1L4.8 11.2M11.2 4.8L12.1 3.9"/><circle cx="8" cy="8" r="4.6"/></svg>"##;

const ICON_BELL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12.2 10.6H3.8C4.4 9.9 4.7 9 4.7 7.8V6.8C4.7 4.9 6.1 3.4 8 3.4C9.9 3.4 11.3 4.9 11.3 6.8V7.8C11.3 9 11.6 9.9 12.2 10.6Z"/><path d="M6.7 12.6C7 13.2 7.5 13.5 8 13.5C8.5 13.5 9 13.2 9.3 12.6"/></svg>"##;

const ICON_CHEVRON_RIGHT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 4 10 8 6 12"/></svg>"##;

const ICON_CHEVRON_DOWN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 6 8 10 12 6"/></svg>"##;

const ICON_CHEVRON_UP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 10 8 6 12 10"/></svg>"##;

const ICON_CLOSE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round"><line x1="4.2" y1="4.2" x2="11.8" y2="11.8"/><line x1="11.8" y1="4.2" x2="4.2" y2="11.8"/></svg>"##;

const ICON_TERMINAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><polyline points="3.2 5.2 6.8 8 3.2 10.8"/><line x1="8.4" y1="11" x2="12.8" y2="11"/></svg>"##;

const ICON_SPARKLES: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.2L9.4 6.6L13.8 8L9.4 9.4L8 13.8L6.6 9.4L2.2 8L6.6 6.6L8 2.2Z"/></svg>"##;

const ICON_CODE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><polyline points="5.5 4.8 2.4 8 5.5 11.2"/><polyline points="10.5 4.8 13.6 8 10.5 11.2"/><line x1="9" y1="3.8" x2="7" y2="12.2"/></svg>"##;

const ICON_SERVER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="2.8" width="11" height="4.4" rx="1.4"/><rect x="2.5" y="8.8" width="11" height="4.4" rx="1.4"/><circle cx="5" cy="5" r="0.6" fill="#000000"/><circle cx="5" cy="11" r="0.6" fill="#000000"/></svg>"##;

const ICON_FOLDER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M2.2 4.4C2.2 3.6 2.8 3 3.6 3H6.2L7.6 4.6H12.4C13.2 4.6 13.8 5.2 13.8 6V11.6C13.8 12.4 13.2 13 12.4 13H3.6C2.8 13 2.2 12.4 2.2 11.6V4.4Z"/></svg>"##;

const ICON_GRIP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="#000000"><circle cx="6" cy="4.2" r="1.05"/><circle cx="10" cy="4.2" r="1.05"/><circle cx="6" cy="8" r="1.05"/><circle cx="10" cy="8" r="1.05"/><circle cx="6" cy="11.8" r="1.05"/><circle cx="10" cy="11.8" r="1.05"/></svg>"##;

const ICON_COMMAND: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M6 6V4.2A1.7 1.7 0 1 0 4.3 6H6ZM10 6V4.2A1.7 1.7 0 1 1 11.7 6H10ZM6 10V11.8A1.7 1.7 0 1 1 4.3 10H6ZM10 10V11.8A1.7 1.7 0 1 0 11.7 10H10ZM6 6H10V10H6V6Z"/></svg>"##;

const ICON_CHECK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><polyline points="3.2 8.4 6.5 11.6 12.8 4.6"/></svg>"##;

const ICON_PALETTE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M8 2.2C4.7 2.2 2.2 4.6 2.2 7.8C2.2 11 4.7 13.5 8 13.5C8.8 13.5 9.4 12.9 9.4 12.1C9.4 11.7 9.2 11.3 9 11C8.8 10.7 8.7 10.4 8.7 10.1C8.7 9.4 9.3 8.9 10 8.9H11.2C12.7 8.9 13.8 7.8 13.8 6.4C13.8 4 11.2 2.2 8 2.2Z"/><circle cx="5.2" cy="7.2" r="0.7" fill="#000000"/><circle cx="7.2" cy="4.9" r="0.7" fill="#000000"/><circle cx="10.2" cy="5.3" r="0.7" fill="#000000"/></svg>"##;

const ICON_TYPOGRAPHY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><polyline points="3.2 4.6 3.2 3.2 12.8 3.2 12.8 4.6"/><line x1="8" y1="3.2" x2="8" y2="12.8"/><line x1="5.8" y1="12.8" x2="10.2" y2="12.8"/></svg>"##;

const ICON_SLIDERS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><line x1="2.5" y1="4.5" x2="13.5" y2="4.5"/><line x1="2.5" y1="8" x2="13.5" y2="8"/><line x1="2.5" y1="11.5" x2="13.5" y2="11.5"/><circle cx="5.5" cy="4.5" r="1.4" fill="#000000"/><circle cx="10.5" cy="8" r="1.4" fill="#000000"/><circle cx="6.5" cy="11.5" r="1.4" fill="#000000"/></svg>"##;

const ICON_KEYBOARD: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><rect x="1.8" y="3.8" width="12.4" height="8.4" rx="1.8"/><line x1="4.4" y1="6.4" x2="4.6" y2="6.4"/><line x1="6.8" y1="6.4" x2="7.0" y2="6.4"/><line x1="9.2" y1="6.4" x2="9.4" y2="6.4"/><line x1="11.4" y1="6.4" x2="11.6" y2="6.4"/><line x1="5.2" y1="9.8" x2="10.8" y2="9.8"/></svg>"##;

const ICON_ROTATE_CCW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 4.2 3 7.2 6 7.2"/><path d="M3.6 7.1A4.8 4.8 0 1 1 4.5 11.4"/></svg>"##;

const ICON_EXTERNAL_LINK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M12.5 9.2V12.2C12.5 12.9 11.9 13.5 11.2 13.5H3.8C3.1 13.5 2.5 12.9 2.5 12.2V4.8C2.5 4.1 3.1 3.5 3.8 3.5H6.8"/><polyline points="9.6 2.5 13.5 2.5 13.5 6.4"/><line x1="7.2" y1="8.8" x2="13.2" y2="2.8"/></svg>"##;

const ICON_BOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><line x1="8" y1="2.2" x2="8" y2="4.4"/><rect x="2.6" y="4.4" width="10.8" height="8.6" rx="2.4"/><circle cx="5.8" cy="8.6" r="0.8" fill="#000000"/><circle cx="10.2" cy="8.6" r="0.8" fill="#000000"/><line x1="6.2" y1="11" x2="9.8" y2="11"/></svg>"##;

const ICON_FILE_DIFF: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M9.5 2.2H4.2C3.5 2.2 3 2.8 3 3.5V12.5C3 13.2 3.5 13.8 4.2 13.8H11.8C12.5 13.8 13 13.2 13 12.5V5.7L9.5 2.2Z"/><line x1="8" y1="6.2" x2="8" y2="9.6"/><line x1="6.3" y1="7.9" x2="9.7" y2="7.9"/><line x1="6.3" y1="11.5" x2="9.7" y2="11.5"/></svg>"##;

const ICON_SEND: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><path d="M13.8 2.4L7.2 9"/><path d="M13.8 2.4L9.6 13.8L7.2 9L2.2 6.4L13.8 2.4Z"/></svg>"##;

const ICON_STOP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="9" height="9" rx="1.8"/></svg>"##;

const ICON_REFRESH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><polyline points="13 3.4 13 6.6 9.8 6.6"/><path d="M12.4 6.5A4.8 4.8 0 1 0 12.2 10.2"/></svg>"##;

const ICON_WRENCH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M10.2 3.2A3 3 0 0 0 6.8 7.5L3 11.3A1.2 1.2 0 1 0 4.7 13L8.5 9.2A3 3 0 0 0 12.8 5.8L11.1 7.5L9.5 7.2L8.8 5.6L10.2 3.2Z"/></svg>"##;

const ICON_BRAIN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M8 3.2C6.4 2.4 4.2 3.2 4 5.2C2.8 5.8 2.4 7.5 3.4 8.8C2.8 10.4 4 12.4 5.8 12.4C6.5 13 7.5 13.2 8 12.6"/><path d="M8 3.2C9.6 2.4 11.8 3.2 12 5.2C13.2 5.8 13.6 7.5 12.6 8.8C13.2 10.4 12 12.4 10.2 12.4C9.5 13 8.5 13.2 8 12.6"/><line x1="8" y1="3.2" x2="8" y2="12.6"/></svg>"##;

const ICON_COPY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="5.5" y="5.5" width="8" height="8" rx="1.6"/><path d="M10.5 5.5V3.9C10.5 3.1 9.9 2.5 9.1 2.5H3.9C3.1 2.5 2.5 3.1 2.5 3.9V9.1C2.5 9.9 3.1 10.5 3.9 10.5H5.5"/></svg>"##;

const ICON_LIGHTBULB: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 11.2C4.3 10.4 3.5 9 3.5 7.4C3.5 4.9 5.5 2.9 8 2.9C10.5 2.9 12.5 4.9 12.5 7.4C12.5 9 11.7 10.4 10.5 11.2"/><path d="M6 11.5V12.6C6 13.3 6.5 13.8 7.2 13.8H8.8C9.5 13.8 10 13.3 10 12.6V11.5"/><path d="M6.4 11.5H9.6"/></svg>"##;

const ICON_ARROW_UP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M8 12.5V3.5"/><path d="M4.2 7.2L8 3.4L11.8 7.2"/></svg>"##;

const ICON_FILE_TEXT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M4.2 2.2H9.6L12.5 5.1V13.2C12.5 13.7 12.1 14.1 11.6 14.1H4.2C3.7 14.1 3.3 13.7 3.3 13.2V3.1C3.3 2.6 3.7 2.2 4.2 2.2Z"/><path d="M9.4 2.2V5.3H12.5"/><path d="M5.6 8.2H10.2"/><path d="M5.6 10.6H8.8"/></svg>"##;

const ICON_PI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M3 4.5H21V7.6H16.8V19.5H13.4V7.6H10.6V14.2H7.2V7.6H3V4.5Z"/></svg>"##;

const ICON_ASTERISK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round"><path d="M8 2.5V13.5"/><path d="M3.2 5.2L12.8 10.8"/><path d="M12.8 5.2L3.2 10.8"/></svg>"##;

const ICON_FOLDER_TREE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M3 2.5V11.5C3 12.1 3.4 12.5 4 12.5H6.5"/><path d="M3 6H6.5"/><rect x="6.5" y="3.5" width="7" height="4" rx="1.2"/><rect x="6.5" y="10" width="7" height="4" rx="1.2"/></svg>"##;

const ICON_KANBAN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="2.5" width="3" height="10.5" rx="0.9"/><rect x="6.5" y="2.5" width="3" height="7" rx="0.9"/><rect x="10.8" y="2.5" width="3" height="9" rx="0.9"/></svg>"##;

const ICON_PLAY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="#000000"><path d="M4.5 3.2L12.6 8L4.5 12.8V3.2Z"/></svg>"##;

const ICON_EYE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M1.8 8C3.1 5.2 5.3 3.8 8 3.8C10.7 3.8 12.9 5.2 14.2 8C12.9 10.8 10.7 12.2 8 12.2C5.3 12.2 3.1 10.8 1.8 8Z"/><circle cx="8" cy="8" r="2"/></svg>"##;

const ICON_TRASH: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M3 4.2H13"/><path d="M5.8 4.2V2.9C5.8 2.4 6.2 2 6.7 2H9.3C9.8 2 10.2 2.4 10.2 2.9V4.2"/><path d="M4.2 4.2L4.9 12.7C5 13.4 5.5 13.8 6.2 13.8H9.8C10.5 13.8 11 13.4 11.1 12.7L11.8 4.2"/></svg>"##;

const ICON_CHEVRON_LEFT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d="M10 3.5L5.5 8L10 12.5"/></svg>"##;

const ICON_LAYOUT_GRID: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><rect x="2.2" y="2.2" width="4.8" height="4.8" rx="1.2"/><rect x="9" y="2.2" width="4.8" height="4.8" rx="1.2"/><rect x="2.2" y="9" width="4.8" height="4.8" rx="1.2"/><rect x="9" y="9" width="4.8" height="4.8" rx="1.2"/></svg>"##;

const ICON_BOOK_OPEN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M2.2 3.5H6C7.1 3.5 8 4.4 8 5.5V13C8 12.1 7.3 11.5 6.4 11.5H2.2V3.5Z"/><path d="M13.8 3.5H10C8.9 3.5 8 4.4 8 5.5V13C8 12.1 8.7 11.5 9.6 11.5H13.8V3.5Z"/></svg>"##;

const ICON_PUZZLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M6.2 2.5A1.5 1.5 0 0 1 9.2 2.5H11.5C12.2 2.5 12.8 3.1 12.8 3.8V6.1A1.5 1.5 0 0 1 12.8 9.1V11.5C12.8 12.2 12.2 12.8 11.5 12.8H8.9A1.5 1.5 0 0 0 5.9 12.8H3.8C3.1 12.8 2.5 12.2 2.5 11.5V9.1A1.5 1.5 0 0 0 2.5 6.1V3.8C2.5 3.1 3.1 2.5 3.8 2.5H6.2Z"/></svg>"##;

const ICON_SUN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round"><circle cx="8" cy="8" r="2.8"/><line x1="8" y1="2" x2="8" y2="3.4"/><line x1="8" y1="12.6" x2="8" y2="14"/><line x1="2" y1="8" x2="3.4" y2="8"/><line x1="12.6" y1="8" x2="14" y2="8"/><line x1="3.8" y1="3.8" x2="4.8" y2="4.8"/><line x1="11.2" y1="11.2" x2="12.2" y2="12.2"/><line x1="12.2" y1="3.8" x2="11.2" y2="4.8"/><line x1="4.8" y1="11.2" x2="3.8" y2="12.2"/></svg>"##;

const ICON_MOON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12.8 9.9A5.2 5.2 0 1 1 6.1 3.2A4.1 4.1 0 0 0 12.8 9.9Z"/></svg>"##;

const ICON_GLOBE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="5.8"/><ellipse cx="8" cy="8" rx="2.6" ry="5.8"/><line x1="2.4" y1="8" x2="13.6" y2="8"/></svg>"##;

const ICON_GIT_COMMIT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.45" stroke-linecap="round" stroke-linejoin="round"><circle cx="8" cy="8" r="2.6"/><line x1="1.8" y1="8" x2="5.4" y2="8"/><line x1="10.6" y1="8" x2="14.2" y2="8"/></svg>"##;

const ICON_INBOX: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"><path d="M2.2 9.2L3.8 3.2H12.2L13.8 9.2V12.2C13.8 12.8 13.3 13.3 12.7 13.3H3.3C2.7 13.3 2.2 12.8 2.2 12.2V9.2Z"/><path d="M2.2 9.2H5.6L6.6 10.8H9.4L10.4 9.2H13.8"/></svg>"##;

const ICON_ZAP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000000" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><polygon points="8.8 1.8 3.2 9 7.6 9 7.2 14.2 12.8 7 8.4 7 8.8 1.8"/></svg>"##;

/// Resolves an AI provider slug (`anthropic`, `openai`, `openai-codex`, `google-vertex`, `xai`,
/// `deepseek`, `github-copilot`, `amazon-bedrock`, `openrouter`, `ollama`, `mistral`, `kimi`)
/// to its embedded monochrome SVG brand asset path.
pub fn provider_icon_path(provider: &str) -> &'static str {
    let lower = provider.trim().to_ascii_lowercase();
    if lower.contains("anthropic") || lower.contains("claude") {
        "icons/provider-anthropic.svg"
    } else if lower.contains("codex") {
        "icons/provider-codex.svg"
    } else if lower.contains("openai") || lower.contains("gpt") {
        "icons/provider-openai.svg"
    } else if lower.contains("google") || lower.contains("vertex") || lower.contains("gemini") {
        "icons/provider-google.svg"
    } else if lower.contains("deepseek") {
        "icons/provider-deepseek.svg"
    } else if lower.contains("xai") || lower.contains("grok") {
        "icons/provider-xai.svg"
    } else if lower.contains("copilot") || lower.contains("github") {
        "icons/provider-copilot.svg"
    } else if lower.contains("bedrock") || lower.contains("amazon") || lower.contains("aws") {
        "icons/provider-bedrock.svg"
    } else if lower.contains("openrouter") {
        "icons/provider-openrouter.svg"
    } else if lower.contains("ollama") || lower.contains("lmstudio") || lower.contains("local") {
        "icons/provider-ollama.svg"
    } else if lower.contains("mistral") {
        "icons/provider-mistral.svg"
    } else if lower.contains("kimi") || lower.contains("moonshot") {
        "icons/provider-moonshot.svg"
    } else {
        "icons/provider-generic.svg"
    }
}

// Claude / Anthropic starburst spark mark (24x24)
const ICON_PROVIDER_ANTHROPIC: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 2.2l1.15 6.45 4.45-4.75-2.65 5.95 6.35-1.45-5.65 3.3 5.95 2.6-6.45-.5 3.65 5.4-5.15-3.95.65 6.5L12 15.6l-2.3 6.15.65-6.5-5.15 3.95 3.65-5.4-6.45.5 5.95-2.6-5.65-3.3 6.35 1.45-2.65-5.95 4.45 4.75z"/></svg>"##;

// OpenAI interlocking 6-petal blossom knot (24x24)
const ICON_PROVIDER_OPENAI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M21.2 10.1a5.4 5.4 0 0 0-.47-4.46 5.5 5.5 0 0 0-5.92-2.64A5.44 5.44 0 0 0 10.7 1.2a5.5 5.5 0 0 0-5.24 3.81 5.44 5.44 0 0 0-3.64 2.64 5.5 5.5 0 0 0 .68 6.45 5.4 5.4 0 0 0 .47 4.46 5.5 5.5 0 0 0 5.92 2.64 5.44 5.44 0 0 0 4.11 1.8 5.5 5.5 0 0 0 5.24-3.81 5.44 5.44 0 0 0 3.64-2.64 5.5 5.5 0 0 0-.68-6.45zm-8.2 11.4a4.08 4.08 0 0 1-2.63-.95l.13-.07 4.37-2.52a.72.72 0 0 0 .36-.62v-6.16l1.85 1.07a.07.07 0 0 1 .04.05v5.1a4.11 4.11 0 0 1-4.12 4.1zm-8.84-3.78a4.08 4.08 0 0 1-.49-2.75l.13.08 4.37 2.52a.72.72 0 0 0 .72 0l5.34-3.08v2.13a.07.07 0 0 1-.03.06l-4.42 2.55a4.11 4.11 0 0 1-5.62-1.51zM3 8.15a4.08 4.08 0 0 1 2.14-1.8v5.2a.72.72 0 0 0 .36.62l5.34 3.08-1.85 1.07a.07.07 0 0 1-.07 0L4.5 13.77A4.11 4.11 0 0 1 3 8.15zm15.17 3.53-5.34-3.08 1.85-1.07a.07.07 0 0 1 .07 0l4.42 2.55a4.11 4.11 0 0 1-.64 7.42v-5.2a.72.72 0 0 0-.36-.62zm1.84-2.77-.13-.08-4.37-2.52a.72.72 0 0 0-.72 0L9.45 9.39V7.26a.07.07 0 0 1 .03-.06l4.42-2.55a4.11 4.11 0 0 1 6.11 4.26zm-11.55 3.8L6.61 11.64a.07.07 0 0 1-.04-.05V6.49a4.11 4.11 0 0 1 6.75-3.15l-.13.07-4.37 2.52a.72.72 0 0 0-.36.62v6.16zm1-2.16L12 9.18l2.54 1.46v2.92L12 15.02l-2.54-1.46v-2.92z"/></svg>"##;

// OpenAI Codex circular ring + inner terminal chevron (24x24)
const ICON_PROVIDER_CODEX: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9.2"/><path d="M8.5 9.5L11.3 12L8.5 14.5"/><line x1="12.7" y1="14.5" x2="15.8" y2="14.5"/></svg>"##;

// Google Gemini / Vertex 4-point curved diamond star (24x24)
const ICON_PROVIDER_GOOGLE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 2C12.75 7.45 16.55 11.25 22 12C16.55 12.75 12.75 16.55 12 22C11.25 16.55 7.45 12.75 2 12C7.45 11.25 11.25 7.45 12 2Z"/></svg>"##;

// DeepSeek leaping whale silhouette (24x24)
const ICON_PROVIDER_DEEPSEEK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M21.2 8.2c-.8 1.5-2.1 2.2-3.4 2.4-.5-2.7-2.9-4.7-6.1-4.7-3.9 0-7.2 2.8-8.1 6.7-.5 2.2.3 4.8 2.4 6 2.5 1.5 6.4 1.4 9.5-.5 2.4-1.5 3.9-3.9 4.5-6.4 1-.4 1.9-1.4 2.1-2.7-.3-.4-.6-.7-.9-.8zM9.6 12.4a1.15 1.15 0 1 1 0-2.3 1.15 1.15 0 0 1 0 2.3z"/></svg>"##;

// xAI / Grok bold geometric diagonal slash-X mark (24x24)
const ICON_PROVIDER_XAI: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M3.2 20.5L10.3 10.6L3.8 3.5H7.2L12.1 9L16.3 3.5H19.4L13.7 11.1L20.8 20.5H17.4L11.9 13.4L6.5 20.5H3.2Z"/></svg>"##;

// GitHub Copilot visor/goggles mark (24x24)
const ICON_PROVIDER_COPILOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 10.5C5 7.4 7.8 5.2 12 5.2C16.2 5.2 19 7.4 19 10.5V14.2C19 16.4 17.2 18 15 18H9C6.8 18 5 16.4 5 14.2V10.5Z"/><rect x="7.5" y="10.2" width="3.6" height="4.2" rx="1.6"/><rect x="12.9" y="10.2" width="3.6" height="4.2" rx="1.6"/><path d="M2.5 12.5V14.5"/><path d="M21.5 12.5V14.5"/></svg>"##;

// Amazon Bedrock isometric cube mark (24x24)
const ICON_PROVIDER_BEDROCK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2.8 20.2 7.4 20.2 16.6 12 21.2 3.8 16.6 3.8 7.4 12 2.8"/><polyline points="3.8 7.4 12 12 20.2 7.4"/><line x1="12" y1="12" x2="12" y2="21.2"/></svg>"##;

// OpenRouter branching arrows mark (24x24)
const ICON_PROVIDER_OPENROUTER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12H8.5C10.5 12 11.5 10.8 12.8 8.8L14.5 6.5H20"/><polyline points="17 3.8 20.2 6.5 17 9.2"/><path d="M8.5 12C10.5 12 11.5 13.2 12.8 15.2L14.5 17.5H20"/><polyline points="17 14.8 20.2 17.5 17 20.2"/></svg>"##;

// Ollama llama head mark (24x24)
const ICON_PROVIDER_OLLAMA: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M7.5 9.5V4.5C7.5 3.6 8.6 3.3 9.2 4L10.8 6.5H13.2L14.8 4C15.4 3.3 16.5 3.6 16.5 4.5V9.5C17.9 10.6 18.8 12.3 18.8 14.2C18.8 17.6 15.8 20 12 20C8.2 20 5.2 17.6 5.2 14.2C5.2 12.3 6.1 10.6 7.5 9.5Z"/><circle cx="9.6" cy="13.2" r="0.9" fill="#000000"/><circle cx="14.4" cy="13.2" r="0.9" fill="#000000"/><path d="M10.8 16.1C11.4 16.7 12.6 16.7 13.2 16.1"/></svg>"##;

// Mistral geometric pixel-M mark (24x24)
const ICON_PROVIDER_MISTRAL: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><rect x="3" y="4" width="3.6" height="3.2"/><rect x="17.4" y="4" width="3.6" height="3.2"/><rect x="3" y="7.6" width="7.2" height="3.2"/><rect x="13.8" y="7.6" width="7.2" height="3.2"/><rect x="3" y="11.2" width="18" height="3.2"/><rect x="3" y="14.8" width="3.6" height="3.2"/><rect x="10.2" y="14.8" width="3.6" height="3.2"/><rect x="17.4" y="14.8" width="3.6" height="3.2"/><rect x="3" y="18.4" width="5.4" height="2.6"/><rect x="15.6" y="18.4" width="5.4" height="2.6"/></svg>"##;

// Moonshot / Kimi crescent moon + star mark (24x24)
const ICON_PROVIDER_MOONSHOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M19.5 14.7A7.8 7.8 0 0 1 9.3 4.5a7.8 7.8 0 1 0 10.2 10.2z"/><circle cx="17.5" cy="6.5" r="1.6"/></svg>"##;

// Generic AI provider stacked layers mark (24x24)
const ICON_PROVIDER_GENERIC: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3 21 7.8 12 12.6 3 7.8 12 3"/><polyline points="3 12.5 12 17.3 21 12.5"/><polyline points="3 17 12 21.8 21 17"/></svg>"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_provider_icon_paths_load_valid_embedded_svgs() {
        let samples = [
            "anthropic",
            "openai",
            "openai-codex",
            "google",
            "google-vertex",
            "deepseek",
            "xai",
            "github-copilot",
            "amazon-bedrock",
            "openrouter",
            "ollama",
            "mistral",
            "kimi",
            "custom-unknown",
        ];
        for sample in samples {
            let path = provider_icon_path(sample);
            let bytes = EmbeddedAssets
                .load(path)
                .expect("asset load")
                .expect("embedded svg bytes present");
            let text = std::str::from_utf8(&bytes).expect("utf8 svg");
            assert!(
                text.starts_with("<svg") && text.ends_with("</svg>"),
                "invalid svg for {sample} at {path}"
            );
        }
    }
}
