//! Isolation & Tools settings page (Apple / Geist Editorial).
//!
//! Covers:
//! 1. Auto-Compaction & Context Window (`~/.omp/agent/config.yml`)
//! 2. Retry & Recovery (`~/.omp/agent/config.yml`)
//! 3. MCP Servers (discovered, isolation, and custom servers with live sync)
//! 4. OMP Tools, LSP, Memory & Subagents
//! 5. Permissions & Sandbox + LayerFS & Ephemeral Sandbox Isolation
//! 6. Collapsible Cross-Provider Policy Mapping table (`isolation-provider-matrix`)

use super::components::{
    collapsible_section, format_delay_ms, format_tokens_short, inline_reset_button,
    omp_choice_row, omp_switch_row, recessed_bg, row_hairline, section_footnote, section_group,
    setting_row_ex, setting_slider_row, segmented_control, status_indicator,
};
use crate::shell::ShellView;
use crate::theme::{ThemeTokens, px, rgb_hex};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::slider::SliderValue;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, div,
};
use term_core::{
    AgentIsolationMode, AgentPermissionMode, AgentSandboxMode, AppSettings,
    EPHEMERAL_SANDBOX_INSTALL_CMD, LAYERFS_INSTALL_CMD, OmpLiveConfig, ProviderSupportLevel,
    all_provider_settings_mappings, build_isolation_mcp_servers, discover_mcp_servers_with_enabled,
    resolve_omp_binary,
};

fn omp_entry_overridden(omp: &OmpLiveConfig, key: &str) -> bool {
    omp.entries
        .iter()
        .any(|e| e.key == key && e.is_overridden)
}

pub fn render(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp_ok = resolve_omp_binary(settings.agent_omp_binary.as_deref()).is_some();

    let mut page = div().w_full().flex().flex_col().gap(px(22.0));

    // Quiet inline status strip for OMP config sync feedback.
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
                    Button::new("iso-status-dismiss")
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
        .child(render_compaction_section(shell, omp_ok, tokens, cx))
        .child(render_retry_section(shell, omp_ok, tokens, cx))
        .child(render_mcp_servers_section(shell, settings, tokens, cx))
        .child(render_omp_tools_section(shell, omp_ok, tokens, cx))
        .child(render_permissions_and_sandbox_section(settings, tokens, cx))
        .child(render_layerfs_and_sandbox_isolation_section(
            shell, settings, tokens, cx,
        ))
        .child(render_provider_matrix_disclosure(
            shell, settings, tokens, cx,
        ))
        .child(section_footnote(
            "Quick slash commands inside any Agent pane: `/mcp` for server toggles, `/sandbox` for policy presets, and `/layerfs` for host branch mounts.",
            tokens,
        ));

    page.into_any_element()
}

fn render_compaction_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp = &shell.omp_live_config;
    let c = &shell.settings_controls;

    let dim = |el: AnyElement| {
        if omp_ok {
            el
        } else {
            div().w_full().opacity(0.45).child(el).into_any_element()
        }
    };

    let thresh_mod = omp_entry_overridden(omp, "compaction.thresholdPercent");
    let reserve_mod = omp_entry_overridden(omp, "compaction.reserveTokens");
    let keep_mod = omp_entry_overridden(omp, "compaction.keepRecentTokens");

    let rows: Vec<AnyElement> = vec![
        dim(omp_switch_row(
            "omp-compact-en",
            "Auto-compaction",
            "Automatically summarize older conversation history before hitting the context limit.",
            "compaction.enabled",
            omp.compaction_enabled,
            tokens,
            cx,
        )),
        setting_slider_row(
            "Compaction trigger threshold",
            Some("Context window percentage at which OMP starts auto-compacting (`compaction.thresholdPercent`)."),
            format!("{}%", omp.compaction_threshold_percent),
            &c.omp_compact_threshold,
            thresh_mod,
            thresh_mod.then(|| {
                inline_reset_button(
                    "rst-omp-compact-threshold",
                    |this, window, cx| {
                        this.settings_controls
                            .omp_compact_threshold
                            .update(cx, |s, cx| {
                                s.set_value(SliderValue::Single(40.0), window, cx);
                            });
                        this.reset_omp_dynamic_setting(
                            "compaction.thresholdPercent".to_string(),
                            cx,
                        );
                    },
                    cx,
                )
            }),
            !omp_ok || !omp.compaction_enabled,
            tokens,
        ),
        setting_slider_row(
            "Reserve output tokens",
            Some("Headroom reserved for the model's response & tool calls (`compaction.reserveTokens`)."),
            format_tokens_short(omp.compaction_reserve_tokens),
            &c.omp_compact_reserve,
            reserve_mod,
            reserve_mod.then(|| {
                inline_reset_button(
                    "rst-omp-compact-reserve",
                    |this, window, cx| {
                        this.settings_controls
                            .omp_compact_reserve
                            .update(cx, |s, cx| {
                                s.set_value(SliderValue::Single(16_384.0), window, cx);
                            });
                        this.reset_omp_dynamic_setting(
                            "compaction.reserveTokens".to_string(),
                            cx,
                        );
                    },
                    cx,
                )
            }),
            !omp_ok || !omp.compaction_enabled,
            tokens,
        ),
        setting_slider_row(
            "Keep recent history tokens",
            Some("Recent turns kept verbatim during compaction (`compaction.keepRecentTokens`)."),
            format_tokens_short(omp.compaction_keep_recent_tokens),
            &c.omp_compact_keep,
            keep_mod,
            keep_mod.then(|| {
                inline_reset_button(
                    "rst-omp-compact-keep",
                    |this, window, cx| {
                        this.settings_controls
                            .omp_compact_keep
                            .update(cx, |s, cx| {
                                s.set_value(SliderValue::Single(20_480.0), window, cx);
                            });
                        this.reset_omp_dynamic_setting(
                            "compaction.keepRecentTokens".to_string(),
                            cx,
                        );
                    },
                    cx,
                )
            }),
            !omp_ok || !omp.compaction_enabled,
            tokens,
        ),
        dim(omp_switch_row(
            "omp-compact-midturn",
            "Mid-turn compaction",
            "Allow OMP to compact inside long multi-tool agent loops without stopping.",
            "compaction.midTurnEnabled",
            omp.compaction_mid_turn_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-compact-autocont",
            "Auto-continue after compaction",
            "Resume execution automatically once compaction finishes.",
            "compaction.autoContinue",
            omp.compaction_auto_continue,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-compact-reads",
            "Supersede duplicate file reads",
            "Drop stale copies of files already re-read later in the session.",
            "compaction.supersedeReads",
            omp.compaction_supersede_reads,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-compact-useless",
            "Drop low-signal tool noise",
            "Prune noisy intermediate tool outputs before summarizing.",
            "compaction.dropUseless",
            omp.compaction_drop_useless,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-extended-ctx",
            "Extended context window",
            "Enable extended 1M-token context tiers when supported by the provider (`extendedContext`).",
            "extendedContext",
            omp.extended_context,
            tokens,
            cx,
        )),
    ];

    let header_action = if omp_ok {
        Some(
            Button::new("iso-omp-sync")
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
        "Auto-Compaction & Context Window",
        Some("Managed directly in ~/.omp/agent/config.yml — controls when OMP summarizes older turns and reserves output tokens."),
        header_action,
        rows,
        tokens,
    )
}

fn render_retry_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp = &shell.omp_live_config;
    let c = &shell.settings_controls;
    let dim = |el: AnyElement| {
        if omp_ok {
            el
        } else {
            div().w_full().opacity(0.45).child(el).into_any_element()
        }
    };

    let max_mod = omp_entry_overridden(omp, "retry.maxRetries");
    let delay_mod = omp_entry_overridden(omp, "retry.baseDelayMs");

    let rows: Vec<AnyElement> = vec![
        dim(omp_switch_row(
            "omp-retry-en",
            "Auto-retry transient API errors",
            "Retry rate limits & temporary network errors with exponential backoff.",
            "retry.enabled",
            omp.retry_enabled,
            tokens,
            cx,
        )),
        setting_slider_row(
            "Max retries",
            Some("Maximum automatic retry attempts before surfacing an error (`retry.maxRetries`)."),
            format!("{}", omp.retry_max_retries),
            &c.omp_retry_max,
            max_mod,
            max_mod.then(|| {
                inline_reset_button(
                    "rst-omp-retry-max",
                    |this, window, cx| {
                        this.settings_controls.omp_retry_max.update(cx, |s, cx| {
                            s.set_value(SliderValue::Single(3.0), window, cx);
                        });
                        this.reset_omp_dynamic_setting("retry.maxRetries".to_string(), cx);
                    },
                    cx,
                )
            }),
            !omp_ok || !omp.retry_enabled,
            tokens,
        ),
        setting_slider_row(
            "Retry base delay",
            Some("Initial backoff delay before the first retry (`retry.baseDelayMs`)."),
            format_delay_ms(omp.retry_base_delay_ms),
            &c.omp_retry_delay_ms,
            delay_mod,
            delay_mod.then(|| {
                inline_reset_button(
                    "rst-omp-retry-delay",
                    |this, window, cx| {
                        this.settings_controls
                            .omp_retry_delay_ms
                            .update(cx, |s, cx| {
                                s.set_value(SliderValue::Single(2_000.0), window, cx);
                            });
                        this.reset_omp_dynamic_setting("retry.baseDelayMs".to_string(), cx);
                    },
                    cx,
                )
            }),
            !omp_ok || !omp.retry_enabled,
            tokens,
        ),
    ];

    section_group(
        "Retry & Recovery",
        Some("Exponential backoff for transient API rate limits and temporary network failures."),
        None,
        rows,
        tokens,
    )
}

fn render_mcp_servers_section(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let cwd = shell.workspace.focused_cwd();
    let mut mcp_servers = discover_mcp_servers_with_enabled(
        Some(&cwd),
        &settings.agent_custom_mcp_servers,
        &settings.agent_disabled_mcp_servers,
        &settings.agent_enabled_mcp_servers,
    );
    mcp_servers.extend(build_isolation_mcp_servers(
        settings.agent_attach_layerfs_mcp,
        settings.agent_layerfs_mcp_admin,
        settings.agent_attach_sandbox_mgmt_mcp,
        settings.agent_attach_sandbox_runtime_mcp,
        settings.agent_attach_sandbox_obs_mcp,
    ));
    let enabled_mcp = mcp_servers.iter().filter(|s| s.enabled).count();

    let rows: Vec<AnyElement> = if mcp_servers.is_empty() {
        vec![
            div()
                .w_full()
                .py(px(12.0))
                .text_size(px(11.8))
                .text_color(tokens.text_muted)
                .child("No MCP servers detected yet. Enable LayerFS / Sandbox MCP below or add a custom server via `/mcp`.")
                .into_any_element(),
        ]
    } else {
        mcp_servers
            .into_iter()
            .map(|srv| {
                let name_toggle = srv.name.clone();
                let name_del = srv.name.clone();
                let is_custom = srv.source == "TermEmu settings";

                div()
                    .id(SharedString::from(format!("settings-mcp-{}", srv.name)))
                    .w_full()
                    .min_h(px(42.0))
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
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.5))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.4))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tokens.text)
                                            .child(srv.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .bg(recessed_bg(tokens))
                                            .font_family(tokens.ui_mono.clone())
                                            .text_size(px(9.8))
                                            .text_color(tokens.text_muted)
                                            .child(srv.transport.kind_label()),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(tokens.ui_mono.clone())
                                    .text_size(px(10.5))
                                    .text_color(tokens.text_faint)
                                    .child(srv.source),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(is_custom, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!(
                                        "settings-mcp-rm-{}",
                                        srv.name
                                    )))
                                    .icon(IconName::Trash)
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let target = name_del.clone();
                                        this.mutate_settings(
                                            move |s| {
                                                s.agent_custom_mcp_servers.retain(|c| {
                                                    !c.name.eq_ignore_ascii_case(&target)
                                                });
                                            },
                                            cx,
                                        );
                                        this.sync_all_agent_mcp_servers(cx);
                                    })),
                                )
                            })
                            .child(
                                Switch::new(SharedString::from(format!(
                                    "settings-mcp-sw-{}",
                                    srv.name
                                )))
                                .checked(srv.enabled)
                                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                    let enabled_v = *checked;
                                    let raw_name = name_toggle.clone();
                                    let key = raw_name.trim().to_ascii_lowercase();
                                    this.mutate_settings(
                                        move |s| {
                                            for custom in &mut s.agent_custom_mcp_servers {
                                                if custom.name.eq_ignore_ascii_case(&raw_name) {
                                                    custom.enabled = enabled_v;
                                                }
                                            }
                                            s.agent_disabled_mcp_servers
                                                .retain(|d| d.trim().to_ascii_lowercase() != key);
                                            s.agent_enabled_mcp_servers
                                                .retain(|e| e.trim().to_ascii_lowercase() != key);
                                            if enabled_v {
                                                s.agent_enabled_mcp_servers.push(key);
                                            } else {
                                                s.agent_disabled_mcp_servers.push(key);
                                            }
                                        },
                                        cx,
                                    );
                                    this.sync_all_agent_mcp_servers(cx);
                                })),
                            ),
                    )
                    .into_any_element()
            })
            .collect()
    };

    let header_action = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .font_family(tokens.ui_mono.clone())
                .text_size(px(10.8))
                .text_color(tokens.text_faint)
                .child(format!("{enabled_mcp} enabled")),
        )
        .child(
            Button::new("settings-mcp-sync")
                .ghost()
                .xsmall()
                .icon(IconName::RefreshCw)
                .label("Sync")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sync_all_agent_mcp_servers(cx);
                })),
        )
        .into_any_element();

    section_group(
        "MCP Servers",
        Some("Discovered, isolation, and custom MCP servers attached to active agent sessions. Also accessible via `/mcp`."),
        Some(header_action),
        rows,
        tokens,
    )
}

fn render_omp_tools_section(
    shell: &ShellView,
    omp_ok: bool,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let omp = &shell.omp_live_config;
    let c = &shell.settings_controls;
    let dim = |el: AnyElement| {
        if omp_ok {
            el
        } else {
            div().w_full().opacity(0.45).child(el).into_any_element()
        }
    };

    let conc_mod = omp_entry_overridden(omp, "task.maxConcurrency");

    let rows: Vec<AnyElement> = vec![
        dim(omp_switch_row(
            "omp-lsp",
            "Language Server Protocol (LSP)",
            "Expose diagnostics, hover, go-to-definition, and symbol search to OMP.",
            "lsp.enabled",
            omp.lsp_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-lsp-diag",
            "LSP diagnostics on write",
            "Automatically return compiler and type errors right after file edits.",
            "lsp.diagnosticsOnWrite",
            omp.lsp_diagnostics_on_write,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-plan",
            "Plan Mode",
            "Allow OMP to draft and request interactive approval on implementation plans.",
            "plan.enabled",
            omp.plan_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "iso-omp-prewalk",
            "Plan-to-fast handoff (prewalk)",
            "Plan todos on the active model, then switch to @smol at the first edit/write (`prewalk.enabled`).",
            "prewalk.enabled",
            omp.prewalk_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-todo",
            "Todo Progress Tracker",
            "Enable the todo tool and sync live task checklists to the Agent composer.",
            "todo.enabled",
            omp.todo_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-todo-reminders",
            "Todo stop reminders",
            "Remind the agent about open todos before stopping and mid-run (`todo.reminders`).",
            "todo.reminders",
            omp.todo_reminders,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-web",
            "Web Search & Fetch",
            "Allow OMP to search the web and cite live documentation.",
            "web_search.enabled",
            omp.web_search_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-ast-edit",
            "Structural AST Edit",
            "Enable syntax-tree aware code transformations.",
            "astEdit.enabled",
            omp.ast_edit_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-browser",
            "Browser automation",
            "Allow OMP to inspect pages and drive headless browser checks.",
            "browser.enabled",
            omp.browser_enabled,
            tokens,
            cx,
        )),
        dim(omp_switch_row(
            "omp-checkpoint",
            "Checkpoints & Rewind",
            "Allow saving and rewinding filesystem checkpoints mid-session.",
            "checkpoint.enabled",
            omp.checkpoint_enabled,
            tokens,
            cx,
        )),
        dim(omp_choice_row(
            "omp-mem",
            "Memory backend",
            "Persistent cross-session memory storage for retain & recall (`memory.backend`).",
            "memory.backend",
            &omp.memory_backend,
            &[("off", "Off"), ("local", "Local"), ("cloud", "Cloud")],
            tokens,
            cx,
        )),
        setting_slider_row(
            "Subagent concurrency",
            Some("Maximum parallel OMP subagent workers (`task.maxConcurrency`)."),
            format!("{}", omp.task_max_concurrency),
            &c.omp_task_concurrency,
            conc_mod,
            conc_mod.then(|| {
                inline_reset_button(
                    "rst-omp-task-concurrency",
                    |this, window, cx| {
                        this.settings_controls
                            .omp_task_concurrency
                            .update(cx, |s, cx| {
                                s.set_value(SliderValue::Single(32.0), window, cx);
                            });
                        this.reset_omp_dynamic_setting("task.maxConcurrency".to_string(), cx);
                    },
                    cx,
                )
            }),
            !omp_ok,
            tokens,
        ),
        dim(omp_switch_row(
            "omp-task-iso",
            "Isolate subagent worktrees",
            "Run parallel editing subagents in isolated worktrees to avoid merge clashes.",
            "task.isolation.enabled",
            omp.task_isolation_enabled,
            tokens,
            cx,
        )),
    ];

    section_group(
        "OMP Tools, LSP, Memory & Subagents",
        Some("Enable or disable OMP's native tool suite, language server diagnostics, persistent memory, and parallel subagents."),
        None,
        rows,
        tokens,
    )
}

fn render_permissions_and_sandbox_section(
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let perm_mod = settings.agent_permission_mode != defaults.agent_permission_mode;
    let sb_mod = settings.agent_sandbox_mode != defaults.agent_sandbox_mode;
    let net_mod = settings.agent_sandbox_network_access != defaults.agent_sandbox_network_access;

    let perm_opts: [(&'static str, bool); 4] = std::array::from_fn(|i| {
        let m = AgentPermissionMode::ALL[i];
        (m.label(), settings.agent_permission_mode == m)
    });
    let sb_opts: [(&'static str, bool); 3] = std::array::from_fn(|i| {
        let m = AgentSandboxMode::ALL[i];
        (m.label(), settings.agent_sandbox_mode == m)
    });

    let rows: Vec<AnyElement> = vec![
        setting_row_ex(
            "Permissions",
            Some(settings.agent_permission_mode.description()),
            perm_mod,
            perm_mod.then(|| {
                inline_reset_button(
                    "rst-agent-perm-mode",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_permission_mode;
                        this.mutate_settings(|s| s.agent_permission_mode = def, cx);
                        this.sync_agent_sandbox_policies(cx);
                    },
                    cx,
                )
            }),
            tokens,
            segmented_control(
                "agent-perm-mode",
                perm_opts,
                tokens,
                |idx, this, _, cx| {
                    let mode = AgentPermissionMode::ALL
                        .get(idx)
                        .copied()
                        .unwrap_or_default();
                    this.mutate_settings(|s| s.agent_permission_mode = mode, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            ),
        ),
        setting_row_ex(
            "Sandbox",
            Some(settings.agent_sandbox_mode.description()),
            sb_mod,
            sb_mod.then(|| {
                inline_reset_button(
                    "rst-agent-sb-mode",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_sandbox_mode;
                        this.mutate_settings(|s| s.agent_sandbox_mode = def, cx);
                        this.sync_agent_sandbox_policies(cx);
                    },
                    cx,
                )
            }),
            tokens,
            segmented_control(
                "agent-sb-mode",
                sb_opts,
                tokens,
                |idx, this, _, cx| {
                    let mode = AgentSandboxMode::ALL
                        .get(idx)
                        .copied()
                        .unwrap_or_default();
                    this.mutate_settings(|s| s.agent_sandbox_mode = mode, cx);
                    this.sync_agent_sandbox_policies(cx);
                },
                cx,
            ),
        ),
        setting_row_ex(
            "Network access",
            Some("Allow package registries, the agent's API, and configured hosts inside sandboxed runs."),
            net_mod,
            net_mod.then(|| {
                inline_reset_button(
                    "rst-agent-sb-net",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_sandbox_network_access;
                        this.mutate_settings(|s| s.agent_sandbox_network_access = def, cx);
                        this.sync_agent_sandbox_policies(cx);
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("agent-sb-net")
                .checked(settings.agent_sandbox_network_access)
                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                    let next = *checked;
                    this.mutate_settings(|s| s.agent_sandbox_network_access = next, cx);
                    this.sync_agent_sandbox_policies(cx);
                }))
                .into_any_element(),
        ),
    ];

    section_group(
        "Permissions & Sandbox",
        Some("Control agent tool approvals, filesystem write boundaries, and network access across all 5 backends."),
        None,
        rows,
        tokens,
    )
}

fn render_layerfs_and_sandbox_isolation_section(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let defaults = AppSettings::default();
    let c = &shell.settings_controls;
    let infra = &shell.isolation_infra;

    let iso_mod = settings.agent_isolation_mode != defaults.agent_isolation_mode;
    let store_mod = settings.agent_layerfs_store != defaults.agent_layerfs_store;
    let lfs_mcp_mod = settings.agent_attach_layerfs_mcp != defaults.agent_attach_layerfs_mcp;
    let lfs_admin_mod = settings.agent_layerfs_mcp_admin != defaults.agent_layerfs_mcp_admin;
    let sbx_mgmt_mod =
        settings.agent_attach_sandbox_mgmt_mcp != defaults.agent_attach_sandbox_mgmt_mcp;
    let sbx_rt_mod =
        settings.agent_attach_sandbox_runtime_mcp != defaults.agent_attach_sandbox_runtime_mcp;
    let sbx_obs_mod =
        settings.agent_attach_sandbox_obs_mcp != defaults.agent_attach_sandbox_obs_mcp;

    let iso_opts: [(&'static str, bool); 4] = std::array::from_fn(|i| {
        let m = AgentIsolationMode::ALL[i];
        (m.label(), settings.agent_isolation_mode == m)
    });

    // Live LayerFS runtime row (flat hairline row — zero inner card nesting).
    let layerfs_desc = if infra.layerfs_fully_ready() {
        "CLI + daemon installed · LayerFS home ready (runs automatically)"
    } else if infra.layerfs_binary.is_some() && infra.layerfs_daemon_binary.is_none() {
        "layerfs-daemon missing — click Complete Setup to build both binaries"
    } else if infra.layerfs_binary.is_some() {
        "CLI + daemon installed · home initializes automatically on Agent open"
    } else {
        "Not installed locally — install to build layerfs + layerfs-daemon"
    };
    let layerfs_control: AnyElement = if infra.layerfs_fully_ready() {
        status_indicator("Ready", tokens.success, tokens)
    } else {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(status_indicator(
                if infra.layerfs_binary.is_some() {
                    "Incomplete"
                } else {
                    "Not installed"
                },
                tokens.warning,
                tokens,
            ))
            .child(
                Button::new("settings-install-layerfs")
                    .label(if infra.layerfs_binary.is_some() {
                        "Complete Setup"
                    } else {
                        "Install LayerFS"
                    })
                    .xsmall()
                    .ghost()
                    .icon(IconName::Terminal)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_command_in_terminal(
                            LAYERFS_INSTALL_CMD.to_string(),
                            window,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    };

    // Live Ephemeral Sandbox runtime row (flat hairline row — zero inner card nesting).
    let sandbox_desc = if infra.sandbox_gateway_running {
        "Gateway running on 127.0.0.1:7878 · sandbox CLIs ready"
    } else if infra.sandbox_installed() {
        if infra.docker_running {
            "Installed · gateway starts automatically on Agent open"
        } else {
            "Installed · start Docker Desktop so gateway can auto-start"
        }
    } else {
        "Not installed locally — install to download macOS arm64 binaries"
    };
    let sandbox_control: AnyElement = if infra.sandbox_gateway_running {
        status_indicator("Running", tokens.success, tokens)
    } else if infra.sandbox_installed() {
        status_indicator(
            if infra.docker_running {
                "Ready"
            } else {
                "Needs Docker"
            },
            tokens.warning,
            tokens,
        )
    } else {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(status_indicator(
                "Not installed",
                tokens.text_faint.opacity(0.6),
                tokens,
            ))
            .child(
                Button::new("settings-install-sandbox")
                    .label("Install Sandbox")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Terminal)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_command_in_terminal(
                            EPHEMERAL_SANDBOX_INSTALL_CMD.to_string(),
                            window,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    };

    let rows: Vec<AnyElement> = vec![
        setting_row_ex(
            "Default workspace isolation",
            Some(settings.agent_isolation_mode.description()),
            iso_mod,
            iso_mod.then(|| {
                inline_reset_button(
                    "rst-agent-iso-mode",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_isolation_mode;
                        this.mutate_settings(|s| s.agent_isolation_mode = def, cx);
                    },
                    cx,
                )
            }),
            tokens,
            segmented_control(
                "agent-iso-mode",
                iso_opts,
                tokens,
                |idx, this, _, cx| {
                    let mode = AgentIsolationMode::ALL
                        .get(idx)
                        .copied()
                        .unwrap_or_default();
                    this.mutate_settings(|s| s.agent_isolation_mode = mode, cx);
                },
                cx,
            ),
        ),
        setting_row_ex(
            "LayerFS store namespace",
            Some("Store prefix used when forking & mounting isolated LayerFS agent branches."),
            store_mod,
            store_mod.then(|| {
                inline_reset_button(
                    "rst-agent-layerfs-store",
                    |this, window, cx| {
                        let def = AppSettings::default().agent_layerfs_store;
                        this.settings_controls
                            .agent_layerfs_store_input
                            .update(cx, |inp, cx| inp.set_value(def.clone(), window, cx));
                        this.mutate_settings(|s| s.agent_layerfs_store = def, cx);
                    },
                    cx,
                )
            }),
            tokens,
            div()
                .w(px(190.0))
                .border_b_1()
                .border_color(tokens.border_subtle)
                .whitespace_nowrap()
                .child(Input::new(&c.agent_layerfs_store_input).small().appearance(false))
                .into_any_element(),
        ),
        setting_row_ex(
            "Auto-attach @layerfs/mcp",
            Some("Expose LayerFS branch, snapshot, mount, diff & publish tools via MCP."),
            lfs_mcp_mod,
            lfs_mcp_mod.then(|| {
                inline_reset_button(
                    "rst-iso-layerfs-mcp",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_attach_layerfs_mcp;
                        this.mutate_settings(|s| s.agent_attach_layerfs_mcp = def, cx);
                        this.sync_all_agent_mcp_servers(cx);
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("iso-layerfs-mcp")
                .checked(settings.agent_attach_layerfs_mcp)
                .on_click(cx.listener(|this, v: &bool, _, cx| {
                    let val = *v;
                    this.mutate_settings(|s| s.agent_attach_layerfs_mcp = val, cx);
                    this.sync_all_agent_mcp_servers(cx);
                }))
                .into_any_element(),
        ),
        setting_row_ex(
            "LayerFS Admin MCP profile",
            Some("Include store management, garbage collection & branch publish tools in @layerfs/mcp."),
            lfs_admin_mod,
            lfs_admin_mod.then(|| {
                inline_reset_button(
                    "rst-iso-layerfs-admin",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_layerfs_mcp_admin;
                        this.mutate_settings(|s| s.agent_layerfs_mcp_admin = def, cx);
                        this.sync_all_agent_mcp_servers(cx);
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("iso-layerfs-admin")
                .checked(settings.agent_layerfs_mcp_admin)
                .on_click(cx.listener(|this, v: &bool, _, cx| {
                    let val = *v;
                    this.mutate_settings(|s| s.agent_layerfs_mcp_admin = val, cx);
                    this.sync_all_agent_mcp_servers(cx);
                }))
                .into_any_element(),
        ),
        setting_row_ex(
            "Ephemeral Sandbox · Management MCP",
            Some("Attach `sandbox-mcp --set management` (create, clone, destroy sandboxes)."),
            sbx_mgmt_mod,
            sbx_mgmt_mod.then(|| {
                inline_reset_button(
                    "rst-iso-sbx-mgmt",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_attach_sandbox_mgmt_mcp;
                        this.mutate_settings(|s| s.agent_attach_sandbox_mgmt_mcp = def, cx);
                        this.sync_all_agent_mcp_servers(cx);
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("iso-sbx-mgmt")
                .checked(settings.agent_attach_sandbox_mgmt_mcp)
                .on_click(cx.listener(|this, v: &bool, _, cx| {
                    let val = *v;
                    this.mutate_settings(|s| s.agent_attach_sandbox_mgmt_mcp = val, cx);
                    this.sync_all_agent_mcp_servers(cx);
                }))
                .into_any_element(),
        ),
        setting_row_ex(
            "Ephemeral Sandbox · Runtime MCP",
            Some("Attach `sandbox-mcp --set runtime` (exec commands & file ops inside sandbox)."),
            sbx_rt_mod,
            sbx_rt_mod.then(|| {
                inline_reset_button(
                    "rst-iso-sbx-runtime",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_attach_sandbox_runtime_mcp;
                        this.mutate_settings(|s| s.agent_attach_sandbox_runtime_mcp = def, cx);
                        this.sync_all_agent_mcp_servers(cx);
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("iso-sbx-runtime")
                .checked(settings.agent_attach_sandbox_runtime_mcp)
                .on_click(cx.listener(|this, v: &bool, _, cx| {
                    let val = *v;
                    this.mutate_settings(|s| s.agent_attach_sandbox_runtime_mcp = val, cx);
                    this.sync_all_agent_mcp_servers(cx);
                }))
                .into_any_element(),
        ),
        setting_row_ex(
            "Ephemeral Sandbox · Observability MCP",
            Some("Attach `sandbox-mcp --set observability` (logs, health & metrics)."),
            sbx_obs_mod,
            sbx_obs_mod.then(|| {
                inline_reset_button(
                    "rst-iso-sbx-obs",
                    |this, _, cx| {
                        let def = AppSettings::default().agent_attach_sandbox_obs_mcp;
                        this.mutate_settings(|s| s.agent_attach_sandbox_obs_mcp = def, cx);
                        this.sync_all_agent_mcp_servers(cx);
                    },
                    cx,
                )
            }),
            tokens,
            Switch::new("iso-sbx-obs")
                .checked(settings.agent_attach_sandbox_obs_mcp)
                .on_click(cx.listener(|this, v: &bool, _, cx| {
                    let val = *v;
                    this.mutate_settings(|s| s.agent_attach_sandbox_obs_mcp = val, cx);
                    this.sync_all_agent_mcp_servers(cx);
                }))
                .into_any_element(),
        ),
        setting_row_ex(
            "Ephemeral-AI-Lab/layerfs",
            Some(layerfs_desc),
            false,
            None,
            tokens,
            layerfs_control,
        ),
        setting_row_ex(
            "Ephemeral-AI-Lab/ephemeral-sandbox",
            Some(sandbox_desc),
            false,
            None,
            tokens,
            sandbox_control,
        ),
    ];

    section_group(
        "LayerFS & Ephemeral Sandbox Isolation",
        Some("Run agent sessions on copy-on-write branched host mounts with LayerFS and isolated containers via Ephemeral Sandbox."),
        None,
        rows,
        tokens,
    )
}

fn render_provider_matrix_disclosure(
    shell: &ShellView,
    settings: &AppSettings,
    tokens: &ThemeTokens,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let open = shell.settings_ui.is_open("isolation-provider-matrix");
    let mappings = all_provider_settings_mappings(settings);

    let mut table_rows: Vec<AnyElement> = Vec::new();
    for (agent_idx, eff) in mappings.into_iter().enumerate() {
        if agent_idx > 0 {
            table_rows.push(div().w_full().py(px(4.0)).child(row_hairline(tokens)).into_any_element());
        }
        let accent = rgb_hex(eff.kind.accent_hex());
        // Agent group header row (borderless, no inner box).
        table_rows.push(
            div()
                .w_full()
                .pt(if agent_idx == 0 { px(0.0) } else { px(4.0) })
                .pb(px(5.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(div().w(px(6.5)).h(px(6.5)).rounded_full().bg(accent))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(tokens.text)
                                .child(eff.kind.display_name()),
                        ),
                )
                .child(
                    div()
                        .font_family(tokens.ui_mono.clone())
                        .text_size(px(10.0))
                        .text_color(tokens.text_faint)
                        .child(eff.protocol),
                )
                .into_any_element(),
        );

        for row in eff.rows() {
            let support_dot = match row.support {
                ProviderSupportLevel::Native => tokens.success,
                ProviderSupportLevel::Emulated => tokens.warning,
                ProviderSupportLevel::Unsupported => tokens.danger,
            };
            table_rows.push(
                div()
                    .w_full()
                    .py(px(4.0))
                    .pl(px(13.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(90.0))
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(tokens.text_muted)
                            .child(row.capability),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(tokens.ui_mono.clone())
                            .text_size(px(10.6))
                            .text_color(tokens.text)
                            .child(row.provider_mechanism.clone()),
                    )
                    .child(
                        div()
                            .w(px(88.0))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .child(status_indicator(row.support.label(), support_dot, tokens)),
                    )
                    .into_any_element(),
            );
        }
    }

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .pb(px(8.0))
                .text_size(px(11.0))
                .text_color(tokens.text_muted)
                .child("Live mapping of TermEmu's unified Permissions, Sandbox, Network, Thinking, Model, and MCP settings onto each agent backend."),
        )
        .children(table_rows)
        .into_any_element();

    collapsible_section(
        "isolation-provider-matrix",
        "Cross-Provider Settings Mapping",
        "5 agents × unified policy",
        open,
        0,
        tokens,
        body,
        cx,
    )
}
