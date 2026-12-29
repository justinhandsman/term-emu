//! Apple / Geist Editorial **Files & Editor** settings page.
//!
//! Controls for the Files explorer sidebar (`⌃⌘E`) and built-in code editor panes.

use super::components::{
    choice_chip, inline_reset_button, section_footnote, section_group, segmented_control,
    setting_row_ex, setting_slider_row,
};
use crate::shell::ShellView;
use crate::theme::{AppThemeState, ThemeTokens, px};
use gpui_kit::component::switch::Switch;
use gpui_kit::{AnyElement, Context, IntoElement, ParentElement, Styled, div};
use term_core::{AppSettings, EditorKeymap};

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();

    let explorer_section = section_group(
        "Files Explorer",
        Some("Toggle the Files side panel in any layout with ⌃⌘E."),
        None,
        vec![
            render_show_hidden_files_row(settings, &defaults, tokens, cx),
            render_auto_hide_files_row(settings, &defaults, tokens, cx),
        ],
        tokens,
    );

    let editor_section = section_group(
        "Code Editor",
        Some("Preferences for editable source panes opened from Files or ⌘-clicked paths."),
        None,
        vec![
            render_editor_keymap_row(settings, &defaults, tokens, cx),
            render_editor_font_size_row(shell, settings, &defaults, tokens, cx),
            render_line_numbers_row(settings, &defaults, tokens, cx),
            render_word_wrap_row(settings, &defaults, tokens, cx),
            render_tab_size_row(settings, &defaults, tokens, cx),
            render_insert_spaces_row(settings, &defaults, tokens, cx),
            render_trim_whitespace_row(settings, &defaults, tokens, cx),
            render_final_newline_row(settings, &defaults, tokens, cx),
        ],
        tokens,
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(explorer_section)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(editor_section)
                .child(section_footnote(
                    "Press ⌘S to save edits in code panes; keymap changes apply immediately to open editors.",
                    tokens,
                )),
        )
        .into_any_element()
}

// ── Files Explorer Rows ──────────────────────────────────────────────────────

fn render_show_hidden_files_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.show_hidden_files != defaults.show_hidden_files;
    let default_val = defaults.show_hidden_files;
    setting_row_ex(
        "Show hidden files",
        Some("Include dotfiles and dot-directories in the explorer tree."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-files-show-hidden",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.show_hidden_files = default_val, cx);
                    this.refresh_files_panel(cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("files-show-hidden")
            .checked(settings.show_hidden_files)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.show_hidden_files = val, cx);
                this.refresh_files_panel(cx);
            }))
            .into_any_element(),
    )
}

fn render_auto_hide_files_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.files_auto_hide_on_open != defaults.files_auto_hide_on_open;
    let default_val = defaults.files_auto_hide_on_open;
    setting_row_ex(
        "Auto-hide sidebar on open",
        Some("Collapse the file tree automatically after opening a file into a pane."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-files-auto-hide",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.files_auto_hide_on_open = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("files-auto-hide-on-open")
            .checked(settings.files_auto_hide_on_open)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.files_auto_hide_on_open = val, cx);
            }))
            .into_any_element(),
    )
}

// ── Code Editor Rows ─────────────────────────────────────────────────────────

fn render_editor_keymap_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.editor_keymap != defaults.editor_keymap;
    let default_km = defaults.editor_keymap;
    setting_row_ex(
        "Editor keymap",
        Some(settings.editor_keymap.description()),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-keymap",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.editor_keymap = default_km, cx);
                    this.show_toast(format!("Editor bindings: {}", default_km.label()), cx);
                },
                cx,
            )
        }),
        tokens,
        segmented_control(
            "files-editor-keymap",
            [
                (
                    EditorKeymap::Direct.label(),
                    settings.editor_keymap == EditorKeymap::Direct,
                ),
                (
                    EditorKeymap::Vim.label(),
                    settings.editor_keymap == EditorKeymap::Vim,
                ),
                (
                    EditorKeymap::Emacs.label(),
                    settings.editor_keymap == EditorKeymap::Emacs,
                ),
                (
                    EditorKeymap::Helix.label(),
                    settings.editor_keymap == EditorKeymap::Helix,
                ),
                (
                    EditorKeymap::Nano.label(),
                    settings.editor_keymap == EditorKeymap::Nano,
                ),
            ],
            tokens,
            |idx, this, _, cx| {
                let km = EditorKeymap::ALL
                    .get(idx)
                    .copied()
                    .unwrap_or(EditorKeymap::Direct);
                this.mutate_settings(|s| s.editor_keymap = km, cx);
                this.show_toast(format!("Editor bindings: {}", km.label()), cx);
            },
            cx,
        ),
    )
}

fn render_editor_font_size_row(
    shell: &ShellView,
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = (settings.viewer_font_size - defaults.viewer_font_size).abs() > 0.05;
    let default_val = defaults.viewer_font_size;
    setting_slider_row(
        "Editor font size",
        Some("Monospace font size inside built-in code viewer and editor panes (10–18 pt)."),
        format!("{:.1} pt", settings.viewer_font_size),
        &shell.settings_controls.viewer_font_size,
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-font-size",
                move |this, window, cx| {
                    this.mutate_settings(|s| s.viewer_font_size = default_val, cx);
                    let next = cx.global::<AppThemeState>().settings.clone();
                    this.settings_controls.sync_from_settings(&next, window, cx);
                },
                cx,
            )
        }),
        false,
        tokens,
    )
}

fn render_line_numbers_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.viewer_line_numbers != defaults.viewer_line_numbers;
    let default_val = defaults.viewer_line_numbers;
    setting_row_ex(
        "Show line numbers",
        Some("Display line number gutters inside the code editor."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-line-numbers",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.viewer_line_numbers = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("editor-line-numbers")
            .checked(settings.viewer_line_numbers)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.viewer_line_numbers = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_word_wrap_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.editor_word_wrap != defaults.editor_word_wrap;
    let default_val = defaults.editor_word_wrap;
    setting_row_ex(
        "Word wrap",
        Some("Soft-wrap long lines inside new code editor panes."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-word-wrap",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.editor_word_wrap = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("editor-word-wrap")
            .checked(settings.editor_word_wrap)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.editor_word_wrap = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_tab_size_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.editor_tab_size != defaults.editor_tab_size;
    let default_val = defaults.editor_tab_size;
    let chips: Vec<AnyElement> = [2u8, 4u8, 8u8]
        .into_iter()
        .map(|sz| {
            choice_chip(
                format!("editor-tab-size-{sz}"),
                format!("{sz} spaces"),
                settings.editor_tab_size == sz,
                tokens,
                move |this, _, cx| {
                    this.mutate_settings(|s| s.editor_tab_size = sz, cx);
                },
                cx,
            )
        })
        .collect();

    setting_row_ex(
        "Tab size",
        Some("Columns per indentation level."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-tab-size",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.editor_tab_size = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .children(chips)
            .into_any_element(),
    )
}

fn render_insert_spaces_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.editor_insert_spaces != defaults.editor_insert_spaces;
    let default_val = defaults.editor_insert_spaces;
    setting_row_ex(
        "Insert spaces",
        Some("Use spaces instead of tab characters when indenting."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-insert-spaces",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.editor_insert_spaces = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("editor-insert-spaces")
            .checked(settings.editor_insert_spaces)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.editor_insert_spaces = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_trim_whitespace_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified =
        settings.editor_trim_trailing_whitespace != defaults.editor_trim_trailing_whitespace;
    let default_val = defaults.editor_trim_trailing_whitespace;
    setting_row_ex(
        "Trim trailing whitespace on save",
        Some("Remove trailing spaces from every line when saving with ⌘S."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-trim-whitespace",
                move |this, _, cx| {
                    this.mutate_settings(
                        |s| s.editor_trim_trailing_whitespace = default_val,
                        cx,
                    );
                },
                cx,
            )
        }),
        tokens,
        Switch::new("editor-trim-trailing-whitespace")
            .checked(settings.editor_trim_trailing_whitespace)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.editor_trim_trailing_whitespace = val, cx);
            }))
            .into_any_element(),
    )
}

fn render_final_newline_row(
    settings: &AppSettings,
    defaults: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let modified = settings.editor_insert_final_newline != defaults.editor_insert_final_newline;
    let default_val = defaults.editor_insert_final_newline;
    setting_row_ex(
        "Insert final newline on save",
        Some("Ensure saved files end with a trailing newline character."),
        modified,
        modified.then(|| {
            inline_reset_button(
                "reset-editor-final-newline",
                move |this, _, cx| {
                    this.mutate_settings(|s| s.editor_insert_final_newline = default_val, cx);
                },
                cx,
            )
        }),
        tokens,
        Switch::new("editor-insert-final-newline")
            .checked(settings.editor_insert_final_newline)
            .on_click(cx.listener(|this, next: &bool, _, cx| {
                let val = *next;
                this.mutate_settings(|s| s.editor_insert_final_newline = val, cx);
            }))
            .into_any_element(),
    )
}
