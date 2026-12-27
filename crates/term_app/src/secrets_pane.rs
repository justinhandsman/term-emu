use crate::theme::{AppThemeState, ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use term_core::{
    PaneId, SecretCategory, SecretEntry, SecretsVault, VaultKeySource, default_vault_path,
    generate_strong_password, load_secrets_vault, save_secrets_vault,
};

#[derive(Debug, Clone)]
pub enum SecretsVaultEvent {
    Focused(PaneId),
    OpenAndFillInBrowser {
        url: String,
        username: String,
        password: String,
    },
    Toast(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultFilter {
    All,
    Favorites,
    Category(SecretCategory),
}

pub struct SecretsVaultView {
    pub pane_id: PaneId,
    vault_path: PathBuf,
    vault: SecretsVault,
    key_source: VaultKeySource,
    load_error: Option<String>,
    filter: VaultFilter,
    selected_id: Option<String>,
    editing: bool,
    reveal_secret: bool,
    copied_field: Option<(&'static str, Instant)>,
    search_input: Entity<InputState>,
    title_input: Entity<InputState>,
    username_input: Entity<InputState>,
    secret_input: Entity<InputState>,
    url_input: Entity<InputState>,
    env_var_input: Entity<InputState>,
    notes_input: Entity<TextareaState>,
    draft_category: SecretCategory,
    focus_handle: FocusHandle,
}

impl EventEmitter<SecretsVaultEvent> for SecretsVaultView {}

impl Focusable for SecretsVaultView {
    fn focus_handle(&self, _cx: &gpui_kit::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SecretsVaultView {
    pub fn new(pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let vault_path = default_vault_path().unwrap_or_else(|| PathBuf::from("secrets.vault.json"));
        let (vault, key_source, load_error) = match load_secrets_vault(&vault_path, true) {
            Ok((v, src)) => (v, src, None),
            Err(err) => (
                SecretsVault {
                    version: 1,
                    entries: Vec::new(),
                },
                VaultKeySource::LocalKeyFile,
                Some(err.to_string()),
            ),
        };
        let selected_id = vault.entries.first().map(|e| e.id.clone());

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search vault…"));
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Item title (e.g. GitHub, OpenAI API)"));
        let username_input = cx.new(|cx| InputState::new(window, cx).placeholder("Username or email"));
        let secret_input = cx.new(|cx| InputState::new(window, cx).placeholder("Password, API key, or token"));
        let url_input = cx.new(|cx| InputState::new(window, cx).placeholder("https://example.com/login"));
        let env_var_input = cx.new(|cx| InputState::new(window, cx).placeholder("OPENAI_API_KEY"));
        let notes_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Recovery codes, workspace notes…")
                .rows(4)
        });

        Self {
            pane_id,
            vault_path,
            vault,
            key_source,
            load_error,
            filter: VaultFilter::All,
            selected_id,
            editing: false,
            reveal_secret: false,
            copied_field: None,
            search_input,
            title_input,
            username_input,
            secret_input,
            url_input,
            env_var_input,
            notes_input,
            draft_category: SecretCategory::Login,
            focus_handle: cx.focus_handle(),
        }
    }

    fn persist(&mut self, cx: &mut Context<Self>) {
        match save_secrets_vault(&self.vault_path, &self.vault, true) {
            Ok(src) => {
                self.key_source = src;
                self.load_error = None;
            }
            Err(err) => {
                self.load_error = Some(err.to_string());
                cx.emit(SecretsVaultEvent::Toast(format!("Vault save failed: {err}")));
            }
        }
    }

    fn seed_editor_from_entry(
        &mut self,
        entry: &SecretEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.draft_category = entry.category;
        let t = entry.title.clone();
        let u = entry.username.clone();
        let s = entry.secret.clone();
        let url = entry.url.clone();
        let env = entry.env_var.clone();
        let notes = entry.notes.clone();
        self.title_input.update(cx, |st, cx| st.set_value(t, window, cx));
        self.username_input.update(cx, |st, cx| st.set_value(u, window, cx));
        self.secret_input.update(cx, |st, cx| st.set_value(s, window, cx));
        self.url_input.update(cx, |st, cx| st.set_value(url, window, cx));
        self.env_var_input.update(cx, |st, cx| st.set_value(env, window, cx));
        self.notes_input.update(cx, |st, cx| st.set_value(notes, window, cx));
    }

    fn create_new_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cat = match self.filter {
            VaultFilter::Category(c) => c,
            _ => SecretCategory::Login,
        };
        let entry = SecretEntry::new("Untitled Secret", cat);
        let id = entry.id.clone();
        self.seed_editor_from_entry(&entry, window, cx);
        self.vault.entries.insert(0, entry);
        self.selected_id = Some(id);
        self.editing = true;
        self.reveal_secret = true;
        self.persist(cx);
        cx.notify();
    }

    fn save_current_edit(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id.clone() else {
            return;
        };
        let title = self.title_input.read(cx).value().trim().to_string();
        let username = self.username_input.read(cx).value().trim().to_string();
        let secret = self.secret_input.read(cx).value().to_string();
        let url = self.url_input.read(cx).value().trim().to_string();
        let env_var = self.env_var_input.read(cx).value().trim().to_string();
        let notes = self.notes_input.read(cx).value().to_string();
        let cat = self.draft_category;

        if let Some(entry) = self.vault.entries.iter_mut().find(|e| e.id == id) {
            entry.title = if title.is_empty() {
                "Untitled Secret".to_string()
            } else {
                title
            };
            entry.category = cat;
            entry.username = username;
            entry.secret = secret;
            entry.url = url;
            entry.env_var = env_var;
            entry.notes = notes;
        }
        self.editing = false;
        self.reveal_secret = false;
        self.persist(cx);
        cx.emit(SecretsVaultEvent::Toast("Secret saved to encrypted vault".into()));
        cx.notify();
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_id.take() else {
            return;
        };
        self.vault.entries.retain(|e| e.id != id);
        self.selected_id = self.vault.entries.first().map(|e| e.id.clone());
        self.editing = false;
        self.reveal_secret = false;
        self.persist(cx);
        cx.emit(SecretsVaultEvent::Toast("Secret deleted".into()));
        cx.notify();
    }

    fn copy_with_feedback(&mut self, field: &'static str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_field = Some((field, Instant::now()));
        cx.emit(SecretsVaultEvent::Toast(format!("Copied {field} to clipboard")));
        cx.notify();
    }

    fn category_icon(cat: SecretCategory) -> (IconName, u32) {
        match cat {
            SecretCategory::Login => (IconName::Globe, 0x38BDF8),
            SecretCategory::ApiKey => (IconName::KeyRound, 0xF59E0B),
            SecretCategory::Token => (IconName::ShieldCheck, 0xA855F7),
            SecretCategory::EnvVar => (IconName::Terminal, 0x4ADE80),
            SecretCategory::SecureNote => (IconName::FileText, 0x94A3B8),
        }
    }
}

impl Render for SecretsVaultView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens: ThemeTokens = cx.global::<AppThemeState>().tokens.clone();
        let is_dark = tokens.is_dark;
        let rail_bg = if is_dark {
            Hsla::white().opacity(0.024)
        } else {
            Hsla::black().opacity(0.022)
        };
        let card_bg = if is_dark {
            Hsla::white().opacity(0.035)
        } else {
            Hsla::black().opacity(0.03)
        };
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        let border_subtle = tokens.border_subtle;

        let query = self.search_input.read(cx).value().trim().to_ascii_lowercase();
        let total_count = self.vault.entries.len();
        let fav_count = self.vault.entries.iter().filter(|e| e.favorite).count();
        let filtered: Vec<SecretEntry> = self
            .vault
            .entries
            .iter()
            .filter(|e| {
                let cat_ok = match self.filter {
                    VaultFilter::All => true,
                    VaultFilter::Favorites => e.favorite,
                    VaultFilter::Category(c) => e.category == c,
                };
                let q_ok = query.is_empty()
                    || e.title.to_ascii_lowercase().contains(&query)
                    || e.username.to_ascii_lowercase().contains(&query)
                    || e.url.to_ascii_lowercase().contains(&query)
                    || e.env_var.to_ascii_lowercase().contains(&query);
                cat_ok && q_ok
            })
            .cloned()
            .collect();

        let selected_entry = self
            .selected_id
            .as_deref()
            .and_then(|id| self.vault.entries.iter().find(|e| e.id == id).cloned());

        let copied_recently = |field: &'static str| {
            self.copied_field
                .is_some_and(|(f, at)| f == field && at.elapsed() <= Duration::from_secs(2))
        };

        let key_badge = match self.key_source {
            VaultKeySource::MacOsKeychain => ("Keychain Encrypted", rgb_hex(0x4ADE80)),
            VaultKeySource::LocalKeyFile => ("Vault Encrypted", rgb_hex(0x38BDF8)),
        };

        div()
            .id(SharedString::from(format!("secrets-vault-{}", self.pane_id.0)))
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().background)
            .flex()
            .flex_row()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.emit(SecretsVaultEvent::Focused(this.pane_id));
                }),
            )
            // 1. Left Sidebar: Vault Categories
            .child(
                div()
                    .w(px(180.0))
                    .flex_none()
                    .h_full()
                    .bg(rail_bg)
                    .border_r_1()
                    .border_color(border_subtle)
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::ShieldCheck)
                                            .size(px(14.0))
                                            .text_color(tokens.accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tokens.text)
                                            .child("Vault"),
                                    ),
                            )
                            .child(
                                Button::new("vault-new-item")
                                    .icon(IconName::Plus)
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_new_entry(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(self.render_filter_row(
                                "vf-all",
                                "All Items",
                                IconName::Layers,
                                tokens.text_muted,
                                total_count,
                                self.filter == VaultFilter::All,
                                VaultFilter::All,
                                &tokens,
                                cx,
                            ))
                            .child(self.render_filter_row(
                                "vf-fav",
                                "Favorites",
                                IconName::Star,
                                rgb_hex(0xF59E0B),
                                fav_count,
                                self.filter == VaultFilter::Favorites,
                                VaultFilter::Favorites,
                                &tokens,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .px(px(6.0))
                            .text_size(px(9.8))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_faint)
                            .child("CATEGORIES"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(SecretCategory::ALL.iter().map(|&cat| {
                                let (ico, hex) = Self::category_icon(cat);
                                let cnt = self
                                    .vault
                                    .entries
                                    .iter()
                                    .filter(|e| e.category == cat)
                                    .count();
                                self.render_filter_row(
                                    SharedString::from(format!("vf-cat-{:?}", cat)),
                                    cat.label(),
                                    ico,
                                    rgb_hex(hex),
                                    cnt,
                                    self.filter == VaultFilter::Category(cat),
                                    VaultFilter::Category(cat),
                                    &tokens,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(card_bg)
                            .border_1()
                            .border_color(border_subtle)
                            .flex()
                            .items_center()
                            .gap(px(5.5))
                            .child(
                                Icon::new(IconName::Lock)
                                    .size(px(11.0))
                                    .text_color(key_badge.1),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(tokens.text_muted)
                                    .child(key_badge.0),
                            ),
                    ),
            )
            // 2. Middle Column: Search + Item List
            .child(
                div()
                    .w(px(236.0))
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(border_subtle)
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(7.0))
                            .border_b_1()
                            .border_color(border_subtle)
                            .child(
                                Input::new(&self.search_input)
                                    .xsmall()
                                    .appearance(false)
                                    .prefix(
                                        Icon::new(IconName::Search)
                                            .size(px(12.0))
                                            .text_color(tokens.text_faint),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("vault-items-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(6.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .when(filtered.is_empty(), |el| {
                                el.child(
                                    div()
                                        .py(px(28.0))
                                        .px(px(10.0))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(11.4))
                                        .text_color(tokens.text_muted)
                                        .child("No secrets yet")
                                        .child(
                                            Button::new("vault-empty-new")
                                                .label("New Secret")
                                                .icon(IconName::Plus)
                                                .outline()
                                                .xsmall()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.create_new_entry(window, cx);
                                                })),
                                        ),
                                )
                            })
                            .children(filtered.into_iter().map(|entry| {
                                let selected = self.selected_id.as_deref() == Some(entry.id.as_str());
                                let (ico, hex) = Self::category_icon(entry.category);
                                let sub = if !entry.username.is_empty() {
                                    entry.username.clone()
                                } else if !entry.env_var.is_empty() {
                                    entry.env_var.clone()
                                } else if !entry.url.is_empty() {
                                    entry.url.clone()
                                } else {
                                    entry.category.singular().to_string()
                                };
                                let id_click = entry.id.clone();
                                div()
                                    .id(SharedString::from(format!("v-item-{}", entry.id)))
                                    .px(px(8.0))
                                    .py(px(7.0))
                                    .rounded(px(7.0))
                                    .when(selected, |d| d.bg(row_selected))
                                    .hover(move |s| {
                                        s.bg(if selected { row_selected } else { row_hover })
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_id = Some(id_click.clone());
                                        this.editing = false;
                                        this.reveal_secret = false;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .w(px(26.0))
                                            .h(px(26.0))
                                            .rounded(px(6.5))
                                            .bg(rgb_hex(hex).opacity(0.14))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                Icon::new(ico)
                                                    .size(px(12.5))
                                                    .text_color(rgb_hex(hex)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(tokens.text)
                                                    .child(entry.title),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(10.5))
                                                    .text_color(tokens.text_faint)
                                                    .child(sub),
                                            ),
                                    )
                                    .when(entry.favorite, |el| {
                                        el.child(
                                            Icon::new(IconName::Star)
                                                .size(px(10.5))
                                                .text_color(rgb_hex(0xF59E0B)),
                                        )
                                    })
                            })),
                    ),
            )
            // 3. Right Inspector / Editor Pane
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .when_some(self.load_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(14.0))
                                .py(px(6.0))
                                .bg(rgb_hex(0xF27983).opacity(0.14))
                                .border_b_1()
                                .border_color(rgb_hex(0xF27983).opacity(0.35))
                                .text_size(px(11.0))
                                .text_color(rgb_hex(0xF27983))
                                .child(err),
                        )
                    })
                    .child(match selected_entry {
                        None => div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(10.0))
                            .child(
                                Icon::new(IconName::KeyRound)
                                    .size(px(28.0))
                                    .text_color(tokens.text_faint),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text_muted)
                                    .child("Select or create a secret"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(tokens.text_faint)
                                    .child("Stored locally with authenticated encryption & macOS Keychain key."),
                            )
                            .into_any_element(),
                        Some(entry) if self.editing => self.render_editor(entry, &tokens, cx),
                        Some(entry) => {
                            let (ico, hex) = Self::category_icon(entry.category);
                            let entry_edit = entry.clone();
                            let entry_id = entry.id.clone();
                            let user_copy = entry.username.clone();
                            let secret_copy = entry.secret.clone();
                            let export_copy = entry.shell_export_line();
                            let url_fill = entry.url.clone();
                            let user_fill = entry.username.clone();
                            let pass_fill = entry.secret.clone();
                            let masked_secret = if entry.secret.is_empty() {
                                "—".to_string()
                            } else if self.reveal_secret {
                                entry.secret.clone()
                            } else {
                                "•".repeat(entry.secret.chars().count().clamp(8, 28))
                            };

                            div()
                                .id("vault-detail-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .p(px(18.0))
                                .flex()
                                .flex_col()
                                .gap(px(14.0))
                                // Header
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(10.0))
                                                .child(
                                                    div()
                                                        .w(px(36.0))
                                                        .h(px(36.0))
                                                        .rounded(px(9.0))
                                                        .bg(rgb_hex(hex).opacity(0.16))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(
                                                            Icon::new(ico)
                                                                .size(px(17.0))
                                                                .text_color(rgb_hex(hex)),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(1.5))
                                                        .child(
                                                            div()
                                                                .text_size(px(15.0))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(tokens.text)
                                                                .child(entry.title.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(10.8))
                                                                .text_color(tokens.text_faint)
                                                                .child(entry.category.singular()),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .child(
                                                    Button::new("vault-toggle-fav")
                                                        .icon(IconName::Star)
                                                        .ghost()
                                                        .xsmall()
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if let Some(e) = this
                                                                .vault
                                                                .entries
                                                                .iter_mut()
                                                                .find(|e| e.id == entry_id)
                                                            {
                                                                e.favorite = !e.favorite;
                                                            }
                                                            this.persist(cx);
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("vault-edit-btn")
                                                        .label("Edit")
                                                        .outline()
                                                        .xsmall()
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.seed_editor_from_entry(
                                                                    &entry_edit,
                                                                    window,
                                                                    cx,
                                                                );
                                                                this.editing = true;
                                                                cx.notify();
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new("vault-delete-btn")
                                                        .icon(IconName::Trash)
                                                        .ghost()
                                                        .xsmall()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.delete_selected(cx);
                                                        })),
                                                ),
                                        ),
                                )
                                // Fields card
                                .child(
                                    div()
                                        .rounded(px(10.0))
                                        .bg(card_bg)
                                        .border_1()
                                        .border_color(border_subtle)
                                        .flex()
                                        .flex_col()
                                        .when(!entry.username.is_empty(), |el| {
                                            el.child(self.render_detail_row(
                                                "USERNAME",
                                                entry.username.clone(),
                                                false,
                                                copied_recently("username"),
                                                "vault-copy-user",
                                                tokens.clone(),
                                                cx.listener(move |this, _, _, cx| {
                                                    this.copy_with_feedback(
                                                        "username",
                                                        user_copy.clone(),
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                        // Secret / Password row with Reveal + Copy
                                        .child(
                                            div()
                                                .px(px(12.0))
                                                .py(px(10.0))
                                                .border_b_1()
                                                .border_color(border_subtle)
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .gap(px(2.0))
                                                        .child(
                                                            div()
                                                                .text_size(px(9.5))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(tokens.text_faint)
                                                                .child("SECRET / PASSWORD"),
                                                        )
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .font_family(tokens.ui_mono.clone())
                                                                .text_size(px(12.2))
                                                                .text_color(tokens.text)
                                                                .child(masked_secret),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .child(
                                                            Button::new("vault-reveal-btn")
                                                                .icon(if self.reveal_secret {
                                                                    IconName::EyeOff
                                                                } else {
                                                                    IconName::Eye
                                                                })
                                                                .ghost()
                                                                .xsmall()
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.reveal_secret =
                                                                            !this.reveal_secret;
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            Button::new("vault-copy-secret")
                                                                .icon(if copied_recently("secret") {
                                                                    IconName::Check
                                                                } else {
                                                                    IconName::Copy
                                                                })
                                                                .ghost()
                                                                .xsmall()
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.copy_with_feedback(
                                                                            "secret",
                                                                            secret_copy.clone(),
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        ),
                                                ),
                                        )
                                        .when(!entry.url.is_empty(), |el| {
                                            let u_copy = entry.url.clone();
                                            el.child(self.render_detail_row(
                                                "WEBSITE",
                                                entry.url.clone(),
                                                true,
                                                copied_recently("url"),
                                                "vault-copy-url",
                                                tokens.clone(),
                                                cx.listener(move |this, _, _, cx| {
                                                    this.copy_with_feedback(
                                                        "url",
                                                        u_copy.clone(),
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                        .when(!entry.env_var.is_empty(), |el| {
                                            let env_val = entry.env_var.clone();
                                            let exp_copy = export_copy.clone();
                                            el.child(self.render_detail_row(
                                                "ENV VARIABLE",
                                                env_val,
                                                true,
                                                copied_recently("export"),
                                                "vault-copy-env",
                                                tokens.clone(),
                                                cx.listener(move |this, _, _, cx| {
                                                    this.copy_with_feedback(
                                                        "export",
                                                        exp_copy.clone(),
                                                        cx,
                                                    );
                                                }),
                                            ))
                                        })
                                        .when(!entry.notes.trim().is_empty(), |el| {
                                            el.child(
                                                div()
                                                    .px(px(12.0))
                                                    .py(px(10.0))
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(3.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(9.5))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(tokens.text_faint)
                                                            .child("NOTES"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.8))
                                                            .text_color(tokens.text_muted)
                                                            .child(entry.notes.clone()),
                                                    ),
                                            )
                                        }),
                                )
                                // Action bar: Copy export + Fill in Built-in Browser
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            Button::new("vault-act-export")
                                                .label("Copy export")
                                                .icon(IconName::Terminal)
                                                .outline()
                                                .xsmall()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.copy_with_feedback(
                                                        "export",
                                                        export_copy.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                        .when(!url_fill.is_empty(), |el| {
                                            el.child(
                                                Button::new("vault-act-browser")
                                                    .label("Open & Fill in Browser")
                                                    .icon(IconName::Globe)
                                                    .primary()
                                                    .xsmall()
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        cx.emit(
                                                            SecretsVaultEvent::OpenAndFillInBrowser {
                                                                url: url_fill.clone(),
                                                                username: user_fill.clone(),
                                                                password: pass_fill.clone(),
                                                            },
                                                        );
                                                    })),
                                            )
                                        }),
                                )
                                .into_any_element()
                        }
                    }),
            )
    }
}

impl SecretsVaultView {
    #[allow(clippy::too_many_arguments)]
    fn render_filter_row(
        &self,
        id: impl Into<SharedString>,
        label: &'static str,
        icon: IconName,
        icon_col: Hsla,
        count: usize,
        active: bool,
        target: VaultFilter,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        div()
            .id(id.into())
            .h(px(28.0))
            .px(px(7.0))
            .rounded(px(6.0))
            .when(active, |d| d.bg(row_selected))
            .hover(move |s| s.bg(if active { row_selected } else { row_hover }))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.filter = target;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(Icon::new(icon).size(px(12.0)).text_color(icon_col))
                    .child(
                        div()
                            .text_size(px(11.6))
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
                            .child(label),
                    ),
            )
            .child(
                div()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.0))
                    .text_color(tokens.text_faint)
                    .child(format!("{count}")),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_detail_row(
        &self,
        label: &'static str,
        value: String,
        mono: bool,
        copied: bool,
        btn_id: &'static str,
        tokens: ThemeTokens,
        on_copy: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
    ) -> gpui_kit::AnyElement {
        div()
            .px(px(12.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(tokens.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text_faint)
                            .child(label),
                    )
                    .child(
                        div()
                            .truncate()
                            .when(mono, |d| d.font_family(tokens.ui_mono.clone()))
                            .text_size(px(12.0))
                            .text_color(tokens.text)
                            .child(value),
                    ),
            )
            .child(
                Button::new(btn_id)
                    .icon(if copied {
                        IconName::Check
                    } else {
                        IconName::Copy
                    })
                    .ghost()
                    .xsmall()
                    .on_click(on_copy),
            )
            .into_any_element()
    }

    fn render_editor(
        &self,
        _entry: SecretEntry,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let border_subtle = tokens.border_subtle;
        let row_hover = tokens.hover_bg;
        let row_selected = tokens.active_bg;
        let draft_cat = self.draft_category;

        div()
            .id("vault-editor-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tokens.text)
                            .child("Edit Secret"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Button::new("vault-edit-cancel")
                                    .label("Cancel")
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("vault-edit-save")
                                    .label("Save")
                                    .primary()
                                    .xsmall()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_current_edit(cx);
                                    })),
                            ),
                    ),
            )
            // Category pills
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(SecretCategory::ALL.iter().map(|&cat| {
                        let active = cat == draft_cat;
                        div()
                            .id(SharedString::from(format!("edit-cat-{:?}", cat)))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(if active {
                                tokens.accent.opacity(0.6)
                            } else {
                                border_subtle
                            })
                            .when(active, |d| d.bg(row_selected))
                            .hover(move |s| s.bg(if active { row_selected } else { row_hover }))
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .text_color(if active {
                                tokens.text
                            } else {
                                tokens.text_muted
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.draft_category = cat;
                                cx.notify();
                            }))
                            .child(cat.singular())
                    })),
            )
            .child(self.render_field("Title", Input::new(&self.title_input).small().into_any_element(), tokens))
            .child(self.render_field("Username / Email", Input::new(&self.username_input).small().into_any_element(), tokens))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(tokens.text_muted)
                                    .child("Password / Secret"),
                            )
                            .child(
                                div()
                                    .id("vault-gen-pw")
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .hover(move |s| s.bg(row_hover))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .text_size(px(10.5))
                                    .text_color(tokens.accent)
                                    .tooltip(|w, cx| {
                                        Tooltip::new("Generate 24-char strong password").build(w, cx)
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let pw = generate_strong_password(24, true);
                                        this.secret_input
                                            .update(cx, |st, cx| st.set_value(pw, window, cx));
                                        cx.notify();
                                    }))
                                    .child(Icon::new(IconName::RefreshCw).size(px(10.5)))
                                    .child("Generate Strong"),
                            ),
                    )
                    .child(Input::new(&self.secret_input).small()),
            )
            .child(self.render_field("Website URL", Input::new(&self.url_input).small().into_any_element(), tokens))
            .child(self.render_field("Env Variable Name", Input::new(&self.env_var_input).small().into_any_element(), tokens))
            .child(self.render_field("Notes", Textarea::new(&self.notes_input).small().into_any_element(), tokens))
            .into_any_element()
    }

    fn render_field(
        &self,
        label: &'static str,
        control: gpui_kit::AnyElement,
        tokens: &ThemeTokens,
    ) -> gpui_kit::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.text_muted)
                    .child(label),
            )
            .child(control)
            .into_any_element()
    }
}
