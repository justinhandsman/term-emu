// Reusable GPUI UI design-system building blocks.
// Public builder methods are intentionally kept available for future panes and views.
#![allow(dead_code, unused_imports)]

pub mod agent_customize_drawer;
pub mod badge;
pub mod button;
pub mod chat;
pub mod data_grid;
pub mod dev_hud;
pub mod disclosure;
pub mod icon;
pub mod list_row;
pub mod markdown;
pub mod modal;
pub mod pane_header;
pub mod pi_modals;
pub mod pi_settings_modal;
pub mod prompt_bar;
pub mod segmented;
pub mod surface;
pub mod switch;
pub mod text_area;
pub mod text_input;
pub mod tooltip;

pub use badge::{Badge, BadgeSize, StatusDot, Tone};
pub use button::{ActionButton, ButtonVariant, IconButton, kbd_badge};
pub use chat::{ComposerShell, InlineToolRow, ThinkingStream, UserMessageBubble};
pub use disclosure::DisclosureCard;
pub use icon::{IconName, icon};
pub use list_row::ListRow;
pub use markdown::{CodeBlock, MarkdownView};
pub use modal::{FieldRow, ModalDialog};
pub use pane_header::PaneHeader;
pub use segmented::{SegmentOption, SegmentedControl};
pub use surface::{Banner, EmptyState, SectionHeader};
pub use switch::{Switch, SwitchSize};
pub use text_area::{SubmitMode, TextArea, TextAreaEvent};
pub use text_input::{TextInput, TextInputEvent};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{BUILTIN_THEMES, ThemeTokens};
    use gpui::px;
    use term_core::AppSettings;

    #[test]
    fn tone_colors_resolve_for_every_builtin_theme() {
        let tones = [
            Tone::Neutral,
            Tone::Accent,
            Tone::Info,
            Tone::Success,
            Tone::Warning,
            Tone::Danger,
        ];
        for pack in BUILTIN_THEMES {
            let settings = AppSettings {
                theme_id: pack.id.to_string(),
                ..AppSettings::default()
            };
            let theme = ThemeTokens::from_settings(&settings);
            for tone in tones {
                let (bg, border, fg) = tone.colors(&theme);
                let dot = tone.dot_color(&theme);
                assert!(bg.a > 0.0);
                assert!(border.a > 0.0);
                assert!(fg.a > 0.0);
                assert!(dot.a > 0.0);
            }
        }
    }

    #[test]
    fn component_builders_construct_cleanly() {
        let _badge = Badge::new("Ready")
            .id("test-badge")
            .tone(Tone::Success)
            .size(BadgeSize::Md)
            .bordered()
            .dot();
        let _dot = StatusDot::new(Tone::Info).size(px(8.0));
        let _switch = Switch::new("test-switch", true).size(SwitchSize::Sm);
        let _btn = ActionButton::new("test-btn", "Run")
            .variant(ButtonVariant::Primary)
            .icon(IconName::Send)
            .compact()
            .tooltip("Run command")
            .disabled(false);
        let _icon_btn = IconButton::new("test-icon-btn", IconName::Close)
            .danger_hover(true)
            .tooltip("Close");
        let _seg = SegmentedControl::new()
            .accent_active()
            .option(SegmentOption::new("seg-1", "One", true).icon(IconName::Bot));
        let _header = PaneHeader::new()
            .icon(IconName::Terminal)
            .title("Inspector")
            .subtitle("src/main.rs")
            .left_children(vec![Badge::new("v1")])
            .right_children(vec![Badge::new("Live").tone(Tone::Accent)]);
        let _section = SectionHeader::new("General").trailing(Badge::new("2"));
        let _banner = Banner::new("Saved", Tone::Success)
            .icon(IconName::Check)
            .on_dismiss("dismiss-banner", |_, _, _| {});
        let _empty = EmptyState::new(IconName::Search, "Nothing found").description("Try again");
        let _row = ListRow::new("row-1", "Cargo.toml")
            .detail("workspace")
            .selected(true);
        let _code = CodeBlock::new("code-1", "fn main() {}").language("rust");
        let _md = MarkdownView::new(42, "# Hello\n- item");
        let _disc = DisclosureCard::new("disc-1", IconName::Wrench, "Tool", false)
            .subtitle("ls -la")
            .subtitle_mono();
        let _modal = ModalDialog::new("modal-1")
            .width(px(400.0))
            .title("Dialog")
            .icon(IconName::Settings);
    }
}
