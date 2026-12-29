//! Providers & Keys settings page (Apple / Geist Editorial).
//!
//! Covers:
//! 1. TermEmu Secrets Vault & Agent Sign-In (all 5 coding agents + 4 core multi-provider keys)
//! 2. OMP Provider Onboarding (flat search, category chips, OAuth sign-in, Vault/env status)
//! 3. Service Tiers & Transports (`~/.omp/agent/config.yml`)
//! 4. Reasoning, Approvals & Model Roles (interactive Sailry effort slider + OMP routing)

use super::components::{
    choice_chip, neutral_plate_bg, omp_choice_row, omp_switch_row, recessed_bg, row_hairline,
    section_footnote, section_group, section_panel, setting_row, status_indicator,
};
use crate::agent_canvas::{
    effort_index_for_ratio, effort_slider_ratio_from_x, render_sailry_effort_track,
    thinking_effort_colors,
};
use crate::agent_pane::infer_provider_meta;
use crate::motion::{slider_spring, spring_f32};
use crate::provider_assets::render_provider_svg;
use crate::shell::ShellView;
use crate::theme::{ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, CursorStyle, DragMoveEvent, EmptyView,
    FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;
use term_core::{
    AgentApiKeyStatus, AgentKind, AppSettings, OMP_PROVIDERS, OmpProviderCategory,
    OmpProviderConnectionState, agent_api_key_status, resolve_omp_binary,
};

#[derive(Clone, Copy)]
struct SettingsThinkingSliderDrag;

fn settings_slider_anim_phase(window: &mut Window, reduce_motion: bool, active: bool) -> f32 {
    if reduce_motion || !active {
        return 0.0;
    }
    static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
    let elapsed = EPOCH.elapsed().as_secs_f32();
    window.request_animation_frame();
    (elapsed * 1.1) % (std::f32::consts::TAU * 16.0)
}

const CORE_VAULT_KEYS: &[(&str, &str)] = &[
    ("Anthropic", "ANTHROPIC_API_KEY"),
    ("OpenAI", "OPENAI_API_KEY"),
    ("Gemini", "GEMINI_API_KEY"),
    ("OpenRouter", "OPENROUTER_API_KEY"),
];

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp = &shell.omp_live_config;
    let omp_ok = resolve_omp_binary(settings.agent_omp_binary.as_deref()).is_some();

    let mut page = div().w_full().flex().flex_col().gap(px(22.0));

    // Quiet inline status feedback strip when saving OMP provider settings.
    if let Some((msg, is_err)) = shell.omp_config_status.clone() {
        let dot_col = if is_err {
            tokens.danger
        } else {
            tokens.success
        };
        page = page.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(7.0))
                .rounded(px(8.0))
                .bg(recessed_bg(tokens))
                .border_1()
                .border_color(if is_err {
                    tokens.danger.opacity(0.35)
                } else {
                    tokens.border_subtle
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_col))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(if is_err { tokens.danger } else { tokens.text })
                                .child(msg),
                        ),
                )
                .child(
                    Button::new("prov-status-dismiss")
                        .icon(IconName::X)
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.omp_config_status = None;
                            cx.notify();
                        })),
                ),
        );
    }

    page = page
        .child(render_vault_and_agent_signin_section(tokens, cx))
        .child(render_omp_provider_onboarding_section(
            shell, omp_ok, tokens, cx,
        ))
        .child(render_service_tiers_section(shell, omp_ok, tokens, cx))
        .child(render_reasoning_and_roles_section(
            shell, omp_ok, tokens, window, cx,
        ));

    if !omp_ok {
        page = page.child(section_footnote(
            "OMP CLI was not detected on PATH. Configure a custom binary path under Agents & Chat to edit `~/.omp/agent/config.yml` settings.",
            tokens,
        ));
    } else if let Some(path) = &omp.config_path {
        page = page.child(section_footnote(
            format!("OMP provider & reasoning settings sync live with {}", path.display()),
            tokens,
        ));
    }

    page.into_any_element()
}

fn render_vault_and_agent_signin_section(
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let hover_bg = tokens.hover_bg;
    let mut rows: Vec<AnyElement> = Vec::with_capacity(AgentKind::ALL.len() + 1);

    for &kind in AgentKind::ALL {
        let accent = rgb_hex(kind.accent_hex());
        let env_var = kind.primary_api_key_env();
        let key_status = agent_api_key_status(env_var);
        let (status_text, status_dot) = match key_status {
            AgentApiKeyStatus::SavedInVault => ("Vault key active", tokens.success),
            AgentApiKeyStatus::FromEnvironment => ("Env key active", tokens.warning),
            AgentApiKeyStatus::Unset => ("CLI OAuth", tokens.text_faint.opacity(0.6)),
        };
        let login_cmd = kind.login_command();

        rows.push(
            div()
                .id(SharedString::from(format!("vault-agent-{}", kind.short_name())))
                .w_full()
                .min_h(px(46.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex_none()
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(6.5))
                                .bg(accent.opacity(0.14))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(render_provider_svg(kind.brand_icon_key(), 13.5, accent)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(1.5))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(7.0))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(tokens.text)
                                                .child(kind.display_name()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(tokens.text_faint)
                                                .child(kind.protocol_label()),
                                        ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(tokens.ui_mono.clone())
                                        .text_size(px(10.5))
                                        .text_color(tokens.text_muted)
                                        .child(env_var),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(status_indicator(status_text, status_dot, tokens))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "vault-agent-signin-{}",
                                        kind.short_name()
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Terminal)
                                    .label("Sign in")
                                    .tooltip(format!("Run `{login_cmd}` in terminal"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.run_command_in_terminal(
                                            login_cmd.to_string(),
                                            window,
                                            cx,
                                        );
                                    })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "vault-agent-key-{}",
                                        kind.short_name()
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::KeyRound)
                                    .label("API Key")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_secrets_vault_pane(window, cx);
                                    })),
                                ),
                        ),
                )
                .into_any_element(),
        );
    }

    // Compact hairline summary row for the 4 core multi-provider API keys.
    let core_key_items = CORE_VAULT_KEYS.iter().map(|&(label, env_var)| {
        let st = agent_api_key_status(env_var);
        let (dot_col, state_hint) = match st {
            AgentApiKeyStatus::SavedInVault => (tokens.success, "Vault"),
            AgentApiKeyStatus::FromEnvironment => (tokens.warning, "Env"),
            AgentApiKeyStatus::Unset => (tokens.text_faint.opacity(0.45), "Unset"),
        };
        div()
            .id(SharedString::from(format!("vault-core-key-{env_var}")))
            .cursor(CursorStyle::PointingHand)
            .px(px(7.0))
            .py(px(3.5))
            .rounded(px(6.0))
            .hover(move |s| s.bg(hover_bg))
            .flex()
            .items_center()
            .gap(px(5.5))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_secrets_vault_pane(window, cx);
            }))
            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(dot_col))
            .child(
                div()
                    .font_family(tokens.ui_mono.clone())
                    .text_size(px(10.5))
                    .text_color(if st == AgentApiKeyStatus::Unset {
                        tokens.text_muted
                    } else {
                        tokens.text
                    })
                    .child(env_var),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(tokens.text_faint)
                    .child(format!("· {label} ({state_hint})")),
            )
    });

    rows.push(
        div()
            .w_full()
            .py(px(9.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(11.8))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tokens.text)
                            .child("Core multi-provider keys"),
                    )
                    .child(
                        div()
                            .text_size(px(10.8))
                            .text_color(tokens.text_faint)
                            .child("Click any key to manage in Vault"),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.0))
                    .children(core_key_items),
            )
            .into_any_element(),
    );

    section_group(
        "TermEmu Vault & Agent Sign-In",
        Some("Encrypted API keys stored in TermEmu's macOS Keychain Secrets Vault are injected automatically into all 5 agents, or sign in via CLI OAuth."),
        Some(
            Button::new("prov-open-vault")
                .ghost()
                .xsmall()
                .icon(IconName::KeyRound)
                .label("Open Vault")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_secrets_vault_pane(window, cx);
                }))
                .into_any_element(),
        ),
        rows,
        tokens,
    )
}

fn render_omp_provider_onboarding_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let snap = &shell.omp_provider_snapshot;
    let connected_total = snap.connected_count();
    let disabled_list = &shell.omp_live_config.disabled_providers;
    let query = shell.omp_provider_search_query.trim().to_lowercase();
    let active_cat = shell.omp_provider_category;
    let only_connected = shell.omp_provider_only_connected;
    let expanded_id = shell.omp_provider_expanded_id;

    let filtered: Vec<_> = OMP_PROVIDERS
        .iter()
        .filter(|spec| {
            if let Some(cat) = active_cat
                && spec.category != cat
            {
                return false;
            }
            if only_connected {
                let has_vault = spec
                    .env_vars
                    .iter()
                    .any(|v| agent_api_key_status(v) == AgentApiKeyStatus::SavedInVault);
                if snap.state_for(spec) == OmpProviderConnectionState::NotConfigured && !has_vault {
                    return false;
                }
            }
            if !query.is_empty() {
                let hay_env = spec
                    .env_vars
                    .iter()
                    .any(|e| e.to_lowercase().contains(&query));
                if !spec.name.to_lowercase().contains(&query)
                    && !spec.id.to_lowercase().contains(&query)
                    && !spec.description.to_lowercase().contains(&query)
                    && !hay_env
                {
                    return false;
                }
            }
            true
        })
        .collect();

    let mut body = div().w_full().flex().flex_col().gap(px(10.0));

    // Quiet inline first-run prompt when no OMP providers are connected yet.
    if omp_ok && connected_total == 0 && !shell.omp_providers_loading {
        body = body.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .rounded(px(7.0))
                .bg(recessed_bg(tokens))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child("Connect your first OMP provider"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child("Sign in via OAuth for Claude, Codex, Gemini, or Copilot, or add an API key to TermEmu's Secrets Vault."),
                        ),
                )
                .child(
                    Button::new("prov-onboard-interactive")
                        .primary()
                        .xsmall()
                        .icon(IconName::Terminal)
                        .label("Interactive Login")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.launch_omp_provider_login(None, window, cx);
                        })),
                ),
        );
    }

    // Flat bottom-hairline search bar + Connected-only & Category filter chips.
    body = body
        .child(
            div()
                .w_full()
                .pb(px(4.0))
                .border_b_1()
                .border_color(tokens.border_subtle)
                .whitespace_nowrap()
                .child(
                    Input::new(&shell.settings_controls.omp_provider_search_input)
                        .small()
                        .appearance(false)
                        .cleanable(true)
                        .prefix(
                            Icon::new(IconName::Search)
                                .size(px(12.0))
                                .text_color(tokens.text_faint),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.0))
                .child(choice_chip(
                    "prov-cat-all",
                    "All",
                    active_cat.is_none() && !only_connected,
                    tokens,
                    |this, _, cx| {
                        this.omp_provider_category = None;
                        this.omp_provider_only_connected = false;
                        cx.notify();
                    },
                    cx,
                ))
                .child(choice_chip(
                    "prov-cat-connected",
                    "Connected only",
                    only_connected,
                    tokens,
                    |this, _, cx| {
                        this.omp_provider_only_connected = !this.omp_provider_only_connected;
                        cx.notify();
                    },
                    cx,
                ))
                .children(OmpProviderCategory::ALL.iter().copied().map(|cat| {
                    choice_chip(
                        format!("prov-cat-{}", cat.label()),
                        cat.label(),
                        active_cat == Some(cat),
                        tokens,
                        move |this, _, cx| {
                            this.omp_provider_category = if this.omp_provider_category == Some(cat)
                            {
                                None
                            } else {
                                Some(cat)
                            };
                            cx.notify();
                        },
                        cx,
                    )
                })),
        );

    // Hairline-separated provider rows (zero nested boxes).
    if filtered.is_empty() {
        body = body.child(
            div()
                .py(px(16.0))
                .text_size(px(12.0))
                .text_color(tokens.text_muted)
                .child("No providers match this filter."),
        );
    } else {
        let mut spaced_rows: Vec<AnyElement> = Vec::with_capacity(filtered.len() * 2);
        for (idx, spec) in filtered.into_iter().enumerate() {
            if idx > 0 {
                spaced_rows.push(row_hairline(tokens));
            }
            let state = snap.state_for(spec);
            let vault_has_key = spec
                .env_vars
                .iter()
                .any(|v| agent_api_key_status(v) == AgentApiKeyStatus::SavedInVault);
            let is_disabled = disabled_list
                .iter()
                .any(|p| p.eq_ignore_ascii_case(spec.id));
            let is_expanded = expanded_id == Some(spec.id);
            let accent = rgb_hex(spec.accent_hex);

            let (status_label, status_dot) = if is_disabled {
                ("Disabled", tokens.text_faint.opacity(0.5))
            } else {
                match state {
                    OmpProviderConnectionState::Connected => ("Connected", tokens.success),
                    OmpProviderConnectionState::EnvSet => ("Env set", tokens.warning),
                    OmpProviderConnectionState::NotConfigured if vault_has_key => {
                        ("Vault key", tokens.success)
                    }
                    OmpProviderConnectionState::NotConfigured => {
                        ("Not set", tokens.text_faint.opacity(0.5))
                    }
                }
            };

            let is_model_provider = !matches!(spec.category, OmpProviderCategory::SearchTools);
            let spec_id = spec.id;
            let login_id = spec.login_id;
            let export_cmd = if !spec.env_vars.is_empty() {
                spec.env_vars
                    .iter()
                    .map(|v| format!("export {v}=\"...\""))
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                String::new()
            };

            spaced_rows.push(
                div()
                    .id(SharedString::from(format!("prov-row-{}", spec.id)))
                    .w_full()
                    .py(px(8.5))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded(px(6.0))
                                            .bg(accent.opacity(0.14))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(render_provider_svg(
                                                spec.icon_key,
                                                13.0,
                                                accent,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.5))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(7.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(12.4))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(tokens.text)
                                                            .child(spec.name),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.2))
                                                            .text_color(tokens.text_faint)
                                                            .child(spec.auth_kind.label()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(10.8))
                                                    .text_color(tokens.text_muted)
                                                    .child(spec.description),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(status_indicator(status_label, status_dot, tokens))
                                    .when(login_id.is_some(), |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!(
                                                "prov-login-{}",
                                                spec.id
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Terminal)
                                            .label("Sign in")
                                            .disabled(!omp_ok)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.launch_omp_provider_login(
                                                    login_id, window, cx,
                                                );
                                            })),
                                        )
                                    })
                                    .when(!spec.env_vars.is_empty(), |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!(
                                                "prov-setup-{}",
                                                spec.id
                                            )))
                                            .ghost()
                                            .xsmall()
                                            .label(if is_expanded { "Hide" } else { "Details" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.omp_provider_expanded_id = if this
                                                    .omp_provider_expanded_id
                                                    == Some(spec_id)
                                                {
                                                    None
                                                } else {
                                                    Some(spec_id)
                                                };
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .when(is_model_provider, |d| {
                                        d.child(
                                            Switch::new(SharedString::from(format!(
                                                "prov-enable-{}",
                                                spec.id
                                            )))
                                            .checked(!is_disabled)
                                            .disabled(!omp_ok)
                                            .on_click(cx.listener(move |this, val: &bool, _, cx| {
                                                this.toggle_omp_disabled_provider(
                                                    spec_id, *val, cx,
                                                );
                                            })),
                                        )
                                    }),
                            ),
                    )
                    .when(is_expanded, |d| {
                        let cmd_copy = export_cmd.clone();
                        d.child(
                            div()
                                .ml(px(34.0))
                                .pl(px(10.0))
                                .border_l_2()
                                .border_color(tokens.border_strong)
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(10.8))
                                        .text_color(tokens.text_muted)
                                        .child("Save these keys in TermEmu's encrypted Secrets Vault or export them in your shell profile, then click Refresh:"),
                                )
                                .when(!export_cmd.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .w_full()
                                            .px(px(10.0))
                                            .py(px(7.0))
                                            .rounded(px(6.0))
                                            .bg(recessed_bg(tokens))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .font_family(tokens.ui_mono.clone())
                                                    .text_size(px(10.8))
                                                    .text_color(tokens.text)
                                                    .child(export_cmd.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        Button::new(SharedString::from(format!(
                                                            "prov-copy-{}",
                                                            spec.id
                                                        )))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(IconName::Copy)
                                                        .label("Copy")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        cmd_copy.clone(),
                                                                    ),
                                                                );
                                                                this.omp_config_status = Some((
                                                                    format!(
                                                                        "Copied {spec_id} env snippet"
                                                                    ),
                                                                    false,
                                                                ));
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        Button::new(SharedString::from(format!(
                                                            "prov-vault-{}",
                                                            spec.id
                                                        )))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(IconName::KeyRound)
                                                        .label("Vault")
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.open_secrets_vault_pane(
                                                                    window, cx,
                                                                );
                                                            },
                                                        )),
                                                    ),
                                            ),
                                    )
                                }),
                        )
                    })
                    .into_any_element(),
            );
        }

        body = body.child(
            div()
                .w_full()
                .pt(px(2.0))
                .border_t_1()
                .border_color(tokens.border_subtle.opacity(0.75))
                .flex()
                .flex_col()
                .children(spaced_rows),
        );
    }

    let header_action = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.8))
                .text_color(if connected_total > 0 {
                    tokens.text_muted
                } else {
                    tokens.text_faint
                })
                .child(format!("{connected_total}/{} connected", OMP_PROVIDERS.len())),
        )
        .child(
            Button::new("prov-refresh")
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .label(if shell.omp_providers_loading {
                    "Checking…"
                } else {
                    "Refresh"
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_provider_snapshot_async(cx);
                })),
        )
        .into_any_element();

    section_panel(
        "OMP Provider Onboarding",
        Some("Connect OMP model & tool providers via OAuth sign-in, encrypted Secrets Vault keys, or shell environment variables."),
        Some(header_action),
        body.into_any_element(),
        tokens,
    )
}

#[allow(clippy::too_many_arguments)]
fn provider_tier_row(
    id_prefix: &'static str,
    icon_slug: &'static str,
    name: &'static str,
    subtitle: &'static str,
    accent: Hsla,
    omp_key: &'static str,
    current: &str,
    options: &[(&'static str, &'static str)],
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let chips: Vec<AnyElement> = options
        .iter()
        .map(|&(val, lbl)| {
            let active = current.eq_ignore_ascii_case(val);
            choice_chip(
                format!("{id_prefix}-{val}"),
                lbl,
                active,
                tokens,
                move |this, _, cx| {
                    if omp_ok {
                        this.set_omp_setting(omp_key, val.to_string(), name, cx);
                    }
                },
                cx,
            )
        })
        .collect();

    div()
        .w_full()
        .min_h(px(42.0))
        .py(px(8.0))
        .when(!omp_ok, |d| d.opacity(0.45))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_none()
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(6.0))
                        .bg(accent.opacity(0.14))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(render_provider_svg(icon_slug, 13.0, accent)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child(subtitle),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(5.0))
                .children(chips),
        )
        .into_any_element()
}

fn render_service_tiers_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp = &shell.omp_live_config;
    let dim = |el: AnyElement| {
        if omp_ok {
            el
        } else {
            div().w_full().opacity(0.45).child(el).into_any_element()
        }
    };

    let rows: Vec<AnyElement> = vec![
        provider_tier_row(
            "tier-google",
            "google",
            "Google",
            "Gemini / Vertex / AI Ultra service tier (`tier.google`).",
            rgb_hex(0x38BDF8),
            "tier.google",
            &omp.tier_google,
            &[
                ("none", "Default"),
                ("priority", "Priority"),
                ("flex", "Flex"),
            ],
            omp_ok,
            tokens,
            cx,
        ),
        provider_tier_row(
            "tier-anthropic",
            "anthropic",
            "Anthropic",
            "Claude API & Subscriptions service tier (`tier.anthropic`).",
            rgb_hex(0xE89B6C),
            "tier.anthropic",
            &omp.tier_anthropic,
            &[
                ("none", "Default"),
                ("priority", "Priority"),
                ("auto", "Auto"),
            ],
            omp_ok,
            tokens,
            cx,
        ),
        provider_tier_row(
            "tier-openai",
            "openai",
            "OpenAI",
            "GPT & Codex Responses service tier (`tier.openai`).",
            rgb_hex(0x34D399),
            "tier.openai",
            &omp.tier_openai,
            &[
                ("auto", "Auto"),
                ("priority", "Priority"),
                ("flex", "Flex"),
            ],
            omp_ok,
            tokens,
            cx,
        ),
        provider_tier_row(
            "tier-fireworks",
            "openrouter",
            "Fireworks",
            "Fireworks & Nexus serving lane (`providers.fireworksTier`).",
            rgb_hex(0xFB923C),
            "providers.fireworksTier",
            &omp.providers_fireworks_tier,
            &[("standard", "Standard"), ("priority", "Priority")],
            omp_ok,
            tokens,
            cx,
        ),
        dim(omp_choice_row(
            "omp-cache-ret",
            "Prompt cache retention",
            "Retention policy forwarded to providers supporting prompt caching (`providers.cacheRetention`).",
            "providers.cacheRetention",
            &omp.providers_cache_retention,
            &[
                ("auto", "Auto"),
                ("short", "Short"),
                ("long", "Long"),
                ("none", "Off"),
            ],
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-anth-keepalive",
            "Anthropic cache keepalive",
            "Keep Claude's 1-hour prompt cache warm while active (`providers.anthropic.cacheKeepalive`).",
            "providers.anthropic.cacheKeepalive",
            omp.providers_anthropic_cache_keepalive,
            tokens,
            cx,
        )),
        dim(omp_choice_row(
            "omp-oai-ws",
            "OpenAI Codex WebSockets",
            "WebSocket transport policy for OpenAI Codex models (`providers.openaiWebsockets`).",
            "providers.openaiWebsockets",
            &omp.providers_openai_websockets,
            &[("auto", "Auto"), ("on", "On"), ("off", "Off")],
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-delta-tunnel",
            "Delta tunnel uploads",
            "Upload only conversation deltas over one WebSocket per session (`providers.deltaTunnel`).",
            "providers.deltaTunnel",
            omp.providers_delta_tunnel,
            tokens,
            cx,
        )),
    ];

    let header_action = if omp_ok {
        Some(
            Button::new("prov-tiers-sync")
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .label(if shell.omp_config_loading {
                    "Syncing…"
                } else {
                    "Sync"
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.refresh_agent_config_async(window, cx);
                }))
                .into_any_element(),
        )
    } else {
        Some(status_indicator("OMP not found", tokens.warning, tokens))
    };

    section_group(
        "Service Tiers & Transports",
        Some("Manage provider service tiers, prompt cache policies, and streaming transports synced with ~/.omp/agent/config.yml."),
        header_action,
        rows,
        tokens,
    )
}

fn render_reasoning_and_roles_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &ThemeTokens,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp = &shell.omp_live_config;
    let config_path_for_open = omp.config_path.clone();

    let dim = |el: AnyElement| {
        if omp_ok {
            el
        } else {
            div().w_full().opacity(0.45).child(el).into_any_element()
        }
    };

    // Interactive Sailry reasoning effort slider row.
    const THINK_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh"];
    let cur_idx = THINK_LEVELS
        .iter()
        .position(|l| omp.default_thinking_level.eq_ignore_ascii_case(l))
        .unwrap_or(4);
    let active_lvl = THINK_LEVELS[cur_idx];
    let (effort_fg, effort_bg) = thinking_effort_colors(active_lvl, tokens);
    let slider_phase = settings_slider_anim_phase(
        window,
        cx.reduce_motion(),
        shell.settings_thinking_drag_ratio.is_some(),
    );
    let target_ratio = shell
        .settings_thinking_drag_ratio
        .unwrap_or_else(|| cur_idx as f32 / (THINK_LEVELS.len() - 1) as f32);
    let visual_ratio = spring_f32(
        "settings-thinking-slider-ratio",
        target_ratio,
        slider_spring(shell.settings_thinking_drag_ratio.is_some()),
        window,
        cx,
    );
    let bounds_measure = Rc::clone(&shell.settings_thinking_slider_bounds);
    let bounds_click = Rc::clone(&shell.settings_thinking_slider_bounds);
    let bounds_tracker = canvas(
        move |bounds, _window, _cx| {
            let w = f32::from(bounds.size.width);
            if w > 1.0 {
                bounds_measure.set((f32::from(bounds.origin.x), w));
            }
        },
        |_bounds, _, _window, _cx| {},
    )
    .size_full()
    .absolute()
    .top_0()
    .left_0();

    let thinking_slider_row = div()
        .w_full()
        .py(px(9.0))
        .when(!omp_ok, |d| d.opacity(0.45))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.5))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(tokens.text)
                                .child("Default thinking effort"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(tokens.text_muted)
                                .child("Drag or click to set initial reasoning depth for new OMP sessions (`defaultThinkingLevel`)."),
                        ),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(2.5))
                        .rounded(px(6.0))
                        .bg(effort_bg)
                        .border_1()
                        .border_color(effort_fg.opacity(0.4))
                        .flex()
                        .items_center()
                        .gap(px(4.5))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(effort_fg)
                        .child(
                            Icon::new(if active_lvl == "xhigh" {
                                IconName::Flame
                            } else {
                                IconName::Zap
                            })
                            .size(px(11.0))
                            .text_color(effort_fg),
                        )
                        .child(active_lvl),
                ),
        )
        .child(
            div()
                .id("settings-thinking-effort-slider")
                .relative()
                .w_full()
                .h(px(34.0))
                .cursor(CursorStyle::ResizeLeftRight)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        let (ox, w) = bounds_click.get();
                        if w > 1.0 {
                            let ratio =
                                effort_slider_ratio_from_x(f32::from(ev.position.x), ox, w);
                            this.settings_thinking_drag_ratio = None;
                            let idx = effort_index_for_ratio(ratio, THINK_LEVELS.len());
                            let next = THINK_LEVELS[idx];
                            if omp_ok
                                && !this
                                    .omp_live_config
                                    .default_thinking_level
                                    .eq_ignore_ascii_case(next)
                            {
                                this.set_omp_setting(
                                    "defaultThinkingLevel",
                                    next.to_string(),
                                    "Default thinking",
                                    cx,
                                );
                            } else {
                                cx.notify();
                            }
                        }
                    }),
                )
                .on_drag(SettingsThinkingSliderDrag, |_, _, _, cx| {
                    cx.new(|_| EmptyView)
                })
                .on_drag_move::<SettingsThinkingSliderDrag>(cx.listener(
                    move |this, ev: &DragMoveEvent<SettingsThinkingSliderDrag>, _, cx| {
                        let ratio = effort_slider_ratio_from_x(
                            f32::from(ev.event.position.x),
                            f32::from(ev.bounds.origin.x),
                            f32::from(ev.bounds.size.width),
                        );
                        this.settings_thinking_drag_ratio = Some(ratio);
                        let idx = effort_index_for_ratio(ratio, THINK_LEVELS.len());
                        let next = THINK_LEVELS[idx];
                        if omp_ok
                            && !this
                                .omp_live_config
                                .default_thinking_level
                                .eq_ignore_ascii_case(next)
                        {
                            this.set_omp_setting(
                                "defaultThinkingLevel",
                                next.to_string(),
                                "Default thinking",
                                cx,
                            );
                        } else {
                            cx.notify();
                        }
                    },
                ))
                .on_drop::<SettingsThinkingSliderDrag>(cx.listener(|this, _, _, cx| {
                    this.settings_thinking_drag_ratio = None;
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.settings_thinking_drag_ratio = None;
                        cx.notify();
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.settings_thinking_drag_ratio = None;
                        cx.notify();
                    }),
                )
                .child(bounds_tracker)
                .child(render_sailry_effort_track(
                    cur_idx,
                    THINK_LEVELS.len(),
                    visual_ratio,
                    shell.settings_thinking_drag_ratio.is_some(),
                    active_lvl,
                    slider_phase,
                    tokens,
                    cx.reduce_motion(),
                )),
        )
        .child(
            div()
                .px(px(6.0))
                .flex()
                .items_center()
                .justify_between()
                .children(THINK_LEVELS.iter().enumerate().map(|(i, &lvl)| {
                    let active = i == cur_idx;
                    let (fg, _) = thinking_effort_colors(lvl, tokens);
                    div()
                        .id(SharedString::from(format!("omp-think-{lvl}")))
                        .cursor(CursorStyle::PointingHand)
                        .px(px(4.0))
                        .py(px(1.5))
                        .rounded(px(4.5))
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { fg } else { tokens.text_faint })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings_thinking_drag_ratio = None;
                            if omp_ok {
                                this.set_omp_setting(
                                    "defaultThinkingLevel",
                                    lvl.to_string(),
                                    "Default thinking",
                                    cx,
                                );
                            }
                        }))
                        .child(lvl)
                })),
        )
        .into_any_element();

    let mut rows: Vec<AnyElement> = vec![
        thinking_slider_row,
        dim(omp_choice_row(
            "omp-auto-max",
            "Auto-thinking max effort",
            "Highest effort OMP's `auto` classifier can resolve (`providers.autoThinkingMaxEffort`).",
            "providers.autoThinkingMaxEffort",
            &omp.providers_auto_thinking_max_effort,
            &[("high", "High"), ("xhigh", "XHigh"), ("max", "Max")],
            tokens,
            cx,
        )),
        dim(omp_choice_row(
            "omp-approval",
            "Tool approval mode",
            "Yolo runs automatically, Write prompts on mutations, Ask confirms every tool (`tools.approvalMode`).",
            "tools.approvalMode",
            &omp.approval_mode,
            &[("yolo", "Yolo"), ("write", "Write"), ("ask", "Ask")],
            tokens,
            cx,
        )),
        dim(omp_choice_row(
            "omp-steer",
            "Mid-turn steering",
            "How immediately-sent messages (double-Enter or ⌘Enter while busy) are delivered to OMP.",
            "steeringMode",
            &omp.steering_mode,
            &[("all", "All"), ("one-at-a-time", "One at a time")],
            tokens,
            cx,
        )),
        dim(omp_choice_row(
            "omp-followup",
            "Follow-up queue",
            "How queued messages (single Enter while busy) drain after the active turn finishes.",
            "followUpMode",
            &omp.follow_up_mode,
            &[("one-at-a-time", "One at a time"), ("all", "All")],
            tokens,
            cx,
        )),
        dim(omp_choice_row(
            "omp-edit-mode",
            "File edit strategy",
            "Algorithm OMP uses to apply code edits safely (`edit.mode`).",
            "edit.mode",
            &omp.edit_mode,
            &[
                ("sloppy", "Sloppy"),
                ("hashline", "Hashline"),
                ("replace", "Replace"),
                ("patch", "Patch"),
            ],
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-prewalk",
            "Plan-to-fast handoff (prewalk)",
            "Plan todos on the active model, then switch to @smol at the first edit/write (`prewalk.enabled`).",
            "prewalk.enabled",
            omp.prewalk_enabled,
            tokens,
            cx,
        )),
    ];

    // Configured OMP model roles as a clean hairline row (no nested card box).
    if !omp.model_roles.is_empty() {
        let role_chips = omp.model_roles.iter().map(|(role, model)| {
            let (pkey, pname, _, col) = infer_provider_meta(model);
            let has_provider = model.contains('/');
            let short = model.rsplit('/').next().unwrap_or(model);
            div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(neutral_plate_bg(tokens))
                .flex()
                .items_center()
                .gap(px(5.5))
                .child(render_provider_svg(&pkey, 11.5, col))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text)
                        .child(role.clone()),
                )
                .when(has_provider, |el| {
                    el.child(
                        div()
                            .text_size(px(10.2))
                            .text_color(tokens.text_faint)
                            .child(pname),
                    )
                })
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.5))
                        .text_color(tokens.text_muted)
                        .child(short.to_string()),
                )
        });

        rows.push(
            setting_row(
                "Configured OMP model roles",
                Some("Role-to-model assignments read from ~/.omp/agent/config.yml."),
                tokens,
                div()
                    .max_w(px(420.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(5.0))
                    .children(role_chips)
                    .into_any_element(),
            ),
        );
    }

    let header_action = config_path_for_open.map(|path| {
        Button::new("omp-edit-config-yml")
            .icon(IconName::FilePen)
            .label("Edit config.yml")
            .xsmall()
            .ghost()
            .on_click(cx.listener(move |this, _, window, cx| {
                if path.is_file() {
                    this.open_file_in_viewer(path.clone(), window, cx);
                }
            }))
            .into_any_element()
    });

    section_group(
        "Reasoning, Approvals & Model Roles",
        Some("Default thinking intensity, approval gates, edit strategy, and role-to-model routing."),
        header_action,
        rows,
        tokens,
    )
}
