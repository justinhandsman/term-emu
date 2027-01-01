//! Read-only ecosystem auto-discovery for existing user provider configurations:
//! - `~/.omp/agent/{.env, models.yml, config.yml, models.db, agent.db}`
//! - `~/.pi/agent/{.env, models.json, auth.json}`
//! - `~/.codex/auth.json`
//! - `~/.emu/{.env, models.yml, models.json}`
//!
//! Ensures `emu` immediately inherits every custom provider, custom model, role default,
//! `disabledProviders` preference, OAuth token, API key, `!command` key script, and
//! cloud env var (`GOOGLE_CLOUD_PROJECT`, `GOOGLE_CLOUD_LOCATION`, `AWS_PROFILE`, `AWS_REGION`)
//! the user already configured in TermEmu / OMP / Pi / Codex — without duplicating or mutating
//! any external files.

use crate::auth::oauth::StoredOAuthToken;
use crate::catalog::{
    Modalities, ModelCatalog, ModelCost, ModelSpec, ProviderAuthKind, ProviderQuirks, ProviderSpec,
};
use crate::types::WireFamily;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Parsed `.env` variables across `~/.pi/agent/.env`, `~/.omp/agent/.env`, and `~/.emu/.env`.
pub fn load_ecosystem_dotenv() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let Some(home) = dirs::home_dir() else {
        return env;
    };
    for path in [
        home.join(".pi").join("agent").join(".env"),
        home.join(".omp").join("agent").join(".env"),
        home.join(".emu").join(".env"),
    ] {
        merge_dotenv_file(&path, &mut env);
    }
    env
}

pub fn merge_dotenv_file(path: &Path, dest: &mut BTreeMap<String, String>) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cleaned = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let Some((k, v)) = cleaned.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let val = strip_wrapping_quotes(v.trim());
        if !val.is_empty() {
            dest.insert(key.to_string(), val.to_string());
        }
    }
}

fn strip_wrapping_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Summary of user defaults/roles/disabled providers extracted from `~/.omp/agent/config.yml`.
#[derive(Debug, Clone, Default)]
pub struct EcosystemConfigHints {
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    pub default_effort: Option<String>,
    pub role_models: BTreeMap<String, (String, String, Option<String>)>,
    pub disabled_providers: BTreeSet<String>,
    pub enabled_providers: BTreeSet<String>,
}

/// Reads `~/.omp/agent/config.yml` (if present) to inherit the user's configured default model,
/// role routing (`modelRoles`), thinking level, and `disabledProviders` / `enabledProviders`.
pub fn load_ecosystem_config_hints() -> EcosystemConfigHints {
    let Some(home) = dirs::home_dir() else {
        return EcosystemConfigHints::default();
    };
    let path = home.join(".omp").join("agent").join("config.yml");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return EcosystemConfigHints::default();
    };
    parse_omp_config_yml(&raw)
}

pub fn parse_omp_config_yml(raw: &str) -> EcosystemConfigHints {
    let mut hints = EcosystemConfigHints::default();
    let Ok(root) = serde_saphyr::from_str::<Value>(raw) else {
        return hints;
    };
    if let Some(arr) = root.get("disabledProviders").and_then(Value::as_array) {
        for v in arr.iter().filter_map(Value::as_str) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                hints.disabled_providers.insert(trimmed.to_string());
                match trimmed {
                    "bedrock" => {
                        hints.disabled_providers.insert("amazon-bedrock".to_string());
                    }
                    "vertex" => {
                        hints.disabled_providers.insert("google-vertex".to_string());
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some(arr) = root.get("enabledProviders").and_then(Value::as_array) {
        for v in arr.iter().filter_map(Value::as_str) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                hints.enabled_providers.insert(trimmed.to_string());
            }
        }
    }
    if let Some(eff) = root.get("defaultThinkingLevel").and_then(Value::as_str) {
        let trimmed = eff.trim();
        if !trimmed.is_empty() {
            hints.default_effort = Some(trimmed.to_string());
        }
    }
    if let Some(roles) = root.get("modelRoles").and_then(Value::as_object) {
        for (role_name, val) in roles {
            let Some(spec) = val.as_str().map(str::trim) else {
                continue;
            };
            if spec.is_empty() || spec.starts_with('@') {
                continue;
            }
            if let Some((prov, model, effort)) = parse_provider_model_effort(spec) {
                if role_name == "default" {
                    hints.default_provider = Some(prov.clone());
                    hints.default_model = Some(model.clone());
                    if effort.is_some() {
                        hints.default_effort = effort.clone();
                    }
                }
                hints
                    .role_models
                    .insert(role_name.clone(), (prov, model, effort));
            }
        }
    }
    hints
}

/// Parses `"google-vertex/gemini-helium:xhigh"` or `"anthropic/claude-opus-5-5:auto"`
/// into `(provider, model, optional_effort)`. Preserves Bedrock `:0` version suffixes.
pub fn parse_provider_model_effort(raw: &str) -> Option<(String, String, Option<String>)> {
    let (prov, rest) = raw.trim().split_once('/')?;
    let prov = prov.trim();
    let rest = rest.trim();
    if prov.is_empty() || rest.is_empty() {
        return None;
    }
    if let Some((model, suffix)) = rest.rsplit_once(':')
        && matches!(
            suffix.to_ascii_lowercase().as_str(),
            "off" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "auto"
        )
    {
        let eff = if suffix.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(suffix.to_ascii_lowercase())
        };
        return Some((prov.to_string(), model.to_string(), eff));
    }
    Some((prov.to_string(), rest.to_string(), None))
}

/// Credential discovered from existing user configs (OMP, Pi, Codex, models.yml/json).
#[derive(Debug, Clone)]
pub enum ImportedSecret {
    /// Static API key string (literal or resolved from env var name).
    ApiKey {
        key: String,
        source: String,
    },
    /// Deferred shell command (`!command` from OMP/Pi `models.yml` / `models.json`).
    ShellCommand {
        command: String,
        source: String,
    },
    /// OAuth bearer token (with optional refresh token + ChatGPT `account_id`).
    OAuth {
        token: StoredOAuthToken,
        account_id: Option<String>,
        source: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct EcosystemAuthBundle {
    pub env_vars: BTreeMap<String, String>,
    pub provider_env: BTreeMap<String, BTreeMap<String, String>>,
    pub secrets: BTreeMap<String, ImportedSecret>,
    pub keyless_providers: BTreeSet<String>,
}

impl EcosystemAuthBundle {
    pub fn load_default() -> Self {
        let mut bundle = Self {
            env_vars: load_ecosystem_dotenv(),
            ..Default::default()
        };
        let Some(home) = dirs::home_dir() else {
            return bundle;
        };

        // 1. Codex CLI OAuth (`~/.codex/auth.json`) -> lowest precedence among foreign stores
        bundle.load_codex_auth_json(&home.join(".codex").join("auth.json"));

        // 2. Pi auth (`~/.pi/agent/auth.json`) & models (`~/.pi/agent/models.json`)
        bundle.load_pi_auth_json(&home.join(".pi").join("agent").join("auth.json"));
        bundle.load_models_file_secrets(
            &home.join(".pi").join("agent").join("models.json"),
            false,
            "pi_models",
        );

        // 3. OMP SQLite auth (`~/.omp/agent/agent.db`) & models (`~/.omp/agent/models.yml`)
        bundle.load_omp_agent_db(&home.join(".omp").join("agent").join("agent.db"));
        bundle.load_models_file_secrets(
            &home.join(".omp").join("agent").join("models.yml"),
            true,
            "omp_models",
        );

        // 4. Emu models files (`~/.emu/models.json`, `~/.emu/models.yml`) -> highest foreign precedence
        bundle.load_models_file_secrets(
            &home.join(".emu").join("models.json"),
            false,
            "emu_models",
        );
        bundle.load_models_file_secrets(&home.join(".emu").join("models.yml"), true, "emu_models");

        bundle
    }

    fn load_codex_auth_json(&mut self, path: &Path) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(val) = serde_json::from_str::<Value>(&raw) else {
            return;
        };
        if let Some(key) = val
            .get("OPENAI_API_KEY")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.secrets.insert(
                "openai".into(),
                ImportedSecret::ApiKey {
                    key: key.to_string(),
                    source: "codex_auth".into(),
                },
            );
        }
        if let Some(tokens) = val.get("tokens").and_then(Value::as_object)
            && let Some(access) = tokens
                .get("access_token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let refresh = tokens
                .get("refresh_token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let account_id = tokens
                .get("account_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            self.secrets.insert(
                "openai-codex".into(),
                ImportedSecret::OAuth {
                    token: StoredOAuthToken {
                        access_token: access.to_string(),
                        refresh_token: refresh,
                        expires_at_secs: None,
                        token_type: Some("Bearer".to_string()),
                        session_token: None,
                        session_expires_at_secs: None,
                    },
                    account_id,
                    source: "codex_oauth".into(),
                },
            );
        }
    }

    fn load_pi_auth_json(&mut self, path: &Path) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
            return;
        };
        for (pid, entry) in map {
            let Some(obj) = entry.as_object() else {
                continue;
            };
            if let Some(env_obj) = obj.get("env").and_then(Value::as_object) {
                let penv = self.provider_env.entry(pid.clone()).or_default();
                for (ek, ev) in env_obj {
                    if let Some(s) = ev.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        penv.insert(ek.clone(), s.to_string());
                        self.env_vars
                            .entry(ek.clone())
                            .or_insert_with(|| s.to_string());
                    }
                }
            }
            let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
            if kind == "oauth"
                && let Some(access) = obj
                    .get("access")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let refresh = obj
                    .get("refresh")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let expires_raw = obj.get("expires").and_then(Value::as_u64);
                let expires_secs = expires_raw.map(|e| if e > 10_000_000_000 { e / 1000 } else { e });
                let account_id = obj
                    .get("accountId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                self.secrets.insert(
                    pid,
                    ImportedSecret::OAuth {
                        token: StoredOAuthToken {
                            access_token: access.to_string(),
                            refresh_token: refresh,
                            expires_at_secs: expires_secs,
                            token_type: Some("Bearer".to_string()),
                            session_token: None,
                            session_expires_at_secs: None,
                        },
                        account_id,
                        source: "pi_auth:oauth".into(),
                    },
                );
            } else if let Some(key) = obj
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let secret = parse_api_key_spec(key, "pi_auth");
                self.secrets.insert(pid, secret);
            }
        }
    }

    fn load_omp_agent_db(&mut self, db_path: &Path) {
        if !db_path.is_file() {
            return;
        }
        let Ok(conn) = rusqlite::Connection::open_with_flags(
            db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return;
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT provider, credential_type, data FROM auth_credentials \
             WHERE disabled_cause IS NULL AND salt IS NULL AND provider NOT LIKE 'mcp_oauth:%' \
             ORDER BY updated_at ASC",
        ) else {
            return;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        }) else {
            return;
        };
        for (provider, ctype, data_json) in rows.flatten() {
            let Ok(val) = serde_json::from_str::<Value>(&data_json) else {
                continue;
            };
            if ctype == "oauth"
                && let Some(access) = val
                    .get("access")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let refresh = val
                    .get("refresh")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let expires_raw = val.get("expires").and_then(Value::as_u64);
                let expires_secs = expires_raw.map(|e| if e > 10_000_000_000 { e / 1000 } else { e });
                let account_id = val
                    .get("accountId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                self.secrets.insert(
                    provider,
                    ImportedSecret::OAuth {
                        token: StoredOAuthToken {
                            access_token: access.to_string(),
                            refresh_token: refresh,
                            expires_at_secs: expires_secs,
                            token_type: Some("Bearer".to_string()),
                            session_token: None,
                            session_expires_at_secs: None,
                        },
                        account_id,
                        source: "omp_db:oauth".into(),
                    },
                );
            } else if let Some(key) = val
                .get("key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                self.secrets.insert(
                    provider,
                    ImportedSecret::ApiKey {
                        key: key.to_string(),
                        source: "omp_db:api_key".into(),
                    },
                );
            }
        }
    }

    fn load_models_file_secrets(&mut self, path: &Path, is_yaml: bool, source_prefix: &str) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let root: Value = if is_yaml {
            let Ok(v) = serde_saphyr::from_str::<Value>(&raw) else {
                return;
            };
            v
        } else {
            let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                return;
            };
            v
        };
        let Some(provs) = root.get("providers").and_then(Value::as_object) else {
            return;
        };
        for (pid, pval) in provs {
            let Some(pobj) = pval.as_object() else {
                continue;
            };
            if pobj.get("auth").and_then(Value::as_str) == Some("none") {
                self.keyless_providers.insert(pid.clone());
            }
            if let Some(raw_key) = pobj
                .get("apiKey")
                .or_else(|| pobj.get("api_key"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                self.secrets
                    .insert(pid.clone(), parse_api_key_spec(raw_key, source_prefix));
            }
        }
    }
}

fn parse_api_key_spec(raw: &str, source_prefix: &str) -> ImportedSecret {
    if let Some(cmd) = raw.strip_prefix('!') {
        return ImportedSecret::ShellCommand {
            command: cmd.trim().to_string(),
            source: format!("{source_prefix}:cmd"),
        };
    }
    // OMP/Pi also allow naming an environment variable directly (e.g. `OPENAI_API_KEY`).
    if !raw.contains(' ')
        && raw.len() <= 64
        && raw
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && raw.contains('_')
        && let Ok(env_val) = std::env::var(raw)
        && !env_val.trim().is_empty()
    {
        return ImportedSecret::ApiKey {
            key: env_val.trim().to_string(),
            source: format!("{source_prefix}:env:{raw}"),
        };
    }
    ImportedSecret::ApiKey {
        key: raw.to_string(),
        source: format!("{source_prefix}:api_key"),
    }
}

/// Executes a `!command` key script (used by OMP/Pi `models.yml`) via `/bin/sh -c`.
pub fn execute_key_command(command: &str) -> anyhow::Result<String> {
    let out = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .env("PATH", term_core::sandbox::enriched_agent_path())
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        anyhow::bail!(
            "apiKey command exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let key = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if key.is_empty() {
        anyhow::bail!("apiKey command produced empty output");
    }
    Ok(key)
}

/// Merges all existing user-configured providers & models from OMP, Pi, and `~/.emu/models.*`
/// into `catalog`, recording `configured_providers` and `disabled_providers`.
pub fn merge_ecosystem_catalog(catalog: &mut ModelCatalog) {
    let Some(home) = dirs::home_dir() else {
        return;
    };

    // 0. Ensure built-in subscription providers (`openai-codex`, `google-ai-ultra`) have
    // sensible defaults even before DB/YAML overlays run.
    ensure_subscription_provider_defaults(catalog);

    // 1. Apply `~/.omp/agent/config.yml` disabledProviders / enabledProviders / modelRoles
    let hints = load_ecosystem_config_hints();
    for p in &hints.disabled_providers {
        catalog.disabled_providers.insert(p.clone());
    }

    // 2. Load OMP `models.db` cached provider catalogs ONLY for providers that are NOT disabled
    // (or are already in catalog / referenced by config).
    merge_omp_models_db(
        catalog,
        &home.join(".omp").join("agent").join("models.db"),
        &hints.disabled_providers,
    );

    // 3. Merge `~/.pi/agent/models.json`
    merge_models_doc_file(
        catalog,
        &home.join(".pi").join("agent").join("models.json"),
        false,
    );

    // 4. Merge `~/.omp/agent/models.yml` (resolves YAML anchors & modelOverrides!)
    merge_models_doc_file(
        catalog,
        &home.join(".omp").join("agent").join("models.yml"),
        true,
    );

    // 5. Merge `~/.emu/models.json` and `~/.emu/models.yml` (highest precedence!)
    merge_models_doc_file(catalog, &home.join(".emu").join("models.json"), false);
    merge_models_doc_file(catalog, &home.join(".emu").join("models.yml"), true);

    // 6. Populate `google-ai-ultra` with Gemini models from `google-vertex` / `google` when empty.
    let gemini_seed: Vec<ModelSpec> = catalog
        .providers
        .get("google-vertex")
        .or_else(|| catalog.providers.get("google"))
        .map(|p| {
            p.models
                .values()
                .filter(|m| m.id.to_ascii_lowercase().contains("gemini"))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if let Some(ultra) = catalog.providers.get_mut("google-ai-ultra")
        && ultra.models.is_empty()
    {
        for mut m in gemini_seed {
            m.provider_id = "google-ai-ultra".to_string();
            ultra.models.insert(m.id.clone(), m);
        }
    }

    // 7. Ensure any `modelRoles` model IDs from `config.yml` exist in the catalog.
    for (prov, mid, _) in hints.role_models.values() {
        if let Some(p) = catalog.providers.get_mut(prov) {
            catalog.configured_providers.insert(prov.clone());
            if !p.models.contains_key(mid) {
                p.models.insert(
                    mid.clone(),
                    ModelSpec {
                        id: mid.clone(),
                        provider_id: prov.clone(),
                        name: mid.clone(),
                        family: prov.clone(),
                        context_window: 200_000,
                        max_output_tokens: 16_384,
                        cost: ModelCost::default(),
                        modalities: Modalities {
                            text: true,
                            image: true,
                            pdf: false,
                            audio: false,
                        },
                        supports_tools: true,
                        supports_reasoning: true,
                        supports_prompt_cache: true,
                        wire_override: None,
                    },
                );
            }
        }
    }
}

fn ensure_subscription_provider_defaults(catalog: &mut ModelCatalog) {
    catalog
        .providers
        .entry("openai-codex".into())
        .or_insert_with(|| ProviderSpec {
            id: "openai-codex".into(),
            name: "OpenAI Codex".into(),
            wire_family: WireFamily::OpenAiResponses,
            base_url: "https://chatgpt.com/backend-api/codex".into(),
            env_vars: Vec::new(),
            auth_kind: ProviderAuthKind::OAuthOrApiKey,
            quirks: ProviderQuirks {
                supports_developer_role: true,
                use_max_completion_tokens: true,
                ..Default::default()
            },
            models: BTreeMap::new(),
            is_local: false,
        });
    catalog
        .providers
        .entry("google-ai-ultra".into())
        .or_insert_with(|| ProviderSpec {
            id: "google-ai-ultra".into(),
            name: "Google AI Ultra".into(),
            wire_family: WireFamily::GoogleGemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            env_vars: Vec::new(),
            auth_kind: ProviderAuthKind::OAuthOrApiKey,
            quirks: ProviderQuirks::default(),
            models: BTreeMap::new(),
            is_local: false,
        });
}

fn merge_omp_models_db(
    catalog: &mut ModelCatalog,
    db_path: &Path,
    disabled: &BTreeSet<String>,
) {
    if !db_path.is_file() {
        return;
    }
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT provider_id, models FROM model_cache \
         WHERE length(models) > 5 ORDER BY updated_at ASC",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return;
    };

    for (raw_pid, models_json) in rows.flatten() {
        // Strip OMP cache suffixes like `github-copilot:models-v2:...` -> `github-copilot`
        let pid = raw_pid.split(':').next().unwrap_or(&raw_pid).to_string();
        if disabled.contains(&pid) {
            continue;
        }
        // Only enrich providers we already know or first-party labs so we don't explode with
        // hundreds of unconfigured third-party gateways from cache.
        if !matches!(
            pid.as_str(),
            "anthropic"
                | "openai"
                | "openai-codex"
                | "google-vertex"
                | "google-ai-ultra"
                | "amazon-bedrock"
                | "azure"
                | "deepseek"
                | "groq"
                | "cerebras"
                | "mistral"
        ) && !catalog.providers.contains_key(&pid)
        {
            continue;
        }
        let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&models_json) else {
            continue;
        };
        for item in &arr {
            merge_omp_style_model_item(catalog, &pid, item, false);
        }
    }
}

pub fn merge_models_doc_file(catalog: &mut ModelCatalog, path: &Path, is_yaml: bool) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    let _ = merge_models_doc_str(catalog, &raw, is_yaml);
}

/// Parses an OMP `models.yml` or Pi `models.json` document and overlays providers,
/// `modelOverrides`, and custom `models` lists into `catalog`.
pub fn merge_models_doc_str(
    catalog: &mut ModelCatalog,
    raw: &str,
    is_yaml: bool,
) -> anyhow::Result<()> {
    let root: Value = if is_yaml {
        serde_saphyr::from_str(raw)?
    } else {
        serde_json::from_str(raw)?
    };
    let Some(provs) = root.get("providers").and_then(Value::as_object) else {
        return Ok(());
    };
    for (pid, pval) in provs {
        let Some(pobj) = pval.as_object() else {
            continue;
        };
        // Explicit declaration in models.yml / models.json marks this provider as configured
        // and overrides any stale disabled entry.
        catalog.configured_providers.insert(pid.clone());
        catalog.disabled_providers.remove(pid);

        let api_str = pobj.get("api").and_then(Value::as_str).unwrap_or("");
        let base_url = pobj
            .get("baseUrl")
            .or_else(|| pobj.get("base_url"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let auth_str = pobj.get("auth").and_then(Value::as_str).unwrap_or("");
        let is_local_url = base_url.contains("localhost") || base_url.contains("127.0.0.1");
        let inferred_wf = map_omp_api_to_wire(api_str, pid, base_url);
        let inferred_auth = map_omp_auth_kind(pid, auth_str, api_str, is_local_url);

        let entry = catalog
            .providers
            .entry(pid.clone())
            .or_insert_with(|| ProviderSpec {
                id: pid.clone(),
                name: pobj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| prettify_provider_name(pid)),
                wire_family: inferred_wf,
                base_url: base_url.to_string(),
                env_vars: Vec::new(),
                auth_kind: inferred_auth,
                quirks: ProviderQuirks::default(),
                models: BTreeMap::new(),
                is_local: is_local_url || (auth_str == "none" && pid != "google-vertex"),
            });

        if let Some(name) = pobj.get("name").and_then(Value::as_str) {
            entry.name = name.to_string();
        }
        if !api_str.is_empty() {
            entry.wire_family = inferred_wf;
        }
        if !base_url.is_empty() {
            entry.base_url = base_url.to_string();
        }
        if !auth_str.is_empty() {
            entry.auth_kind = inferred_auth;
            if is_local_url || (auth_str == "none" && pid != "google-vertex") {
                entry.is_local = true;
            }
        }
        if let Some(headers) = pobj.get("headers").and_then(Value::as_object) {
            for (hk, hv) in headers {
                if let Some(s) = hv.as_str() {
                    entry.quirks.extra_headers.insert(hk.clone(), s.to_string());
                }
            }
        }

        // Apply `modelOverrides` (updates existing models or creates entries for them)
        if let Some(overrides) = pobj.get("modelOverrides").and_then(Value::as_object) {
            for (mid, mval) in overrides {
                apply_model_override(catalog, pid, mid, mval);
            }
        }

        // Apply explicit `models` list
        if let Some(models_arr) = pobj.get("models").and_then(Value::as_array) {
            for item in models_arr {
                merge_omp_style_model_item(catalog, pid, item, true);
            }
        }
    }
    Ok(())
}

fn apply_model_override(catalog: &mut ModelCatalog, pid: &str, mid: &str, mval: &Value) {
    let Some(obj) = mval.as_object() else {
        return;
    };
    let Some(provider) = catalog.providers.get_mut(pid) else {
        return;
    };
    let wire = provider.wire_family;
    let model = provider
        .models
        .entry(mid.to_string())
        .or_insert_with(|| ModelSpec {
            id: mid.to_string(),
            provider_id: pid.to_string(),
            name: mid.to_string(),
            family: pid.to_string(),
            context_window: 200_000,
            max_output_tokens: 16_384,
            cost: ModelCost::default(),
            modalities: Modalities {
                text: true,
                image: true,
                pdf: false,
                audio: false,
            },
            supports_tools: true,
            supports_reasoning: true,
            supports_prompt_cache: matches!(
                wire,
                WireFamily::AnthropicMessages
                    | WireFamily::OpenAiResponses
                    | WireFamily::AwsBedrockConverse
                    | WireFamily::GoogleGemini
            ),
            wire_override: None,
        });
    apply_omp_model_fields(model, obj);
}

fn merge_omp_style_model_item(
    catalog: &mut ModelCatalog,
    pid: &str,
    item: &Value,
    overwrite_existing: bool,
) {
    let Some(obj) = item.as_object() else {
        return;
    };
    let Some(mid) = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    // Skip non-text image-only / embedding models from OMP cache
    if let Some(kind) = obj.get("kind").and_then(Value::as_str)
        && matches!(kind, "image" | "embedding" | "audio" | "tts")
    {
        return;
    }

    let api_str = obj.get("api").and_then(Value::as_str).unwrap_or("");
    let base_url = obj.get("baseUrl").and_then(Value::as_str).unwrap_or("");

    let Some(provider) = catalog.providers.get_mut(pid) else {
        return;
    };
    if !overwrite_existing && provider.models.contains_key(mid) {
        return;
    }
    let wire_override = if !api_str.is_empty() {
        let wf = map_omp_api_to_wire(api_str, pid, base_url);
        if wf != provider.wire_family {
            Some(wf)
        } else {
            None
        }
    } else {
        None
    };

    let model = provider
        .models
        .entry(mid.to_string())
        .or_insert_with(|| ModelSpec {
            id: mid.to_string(),
            provider_id: pid.to_string(),
            name: mid.to_string(),
            family: pid.to_string(),
            context_window: 128_000,
            max_output_tokens: 16_384,
            cost: ModelCost::default(),
            modalities: Modalities {
                text: true,
                image: false,
                pdf: false,
                audio: false,
            },
            supports_tools: true,
            supports_reasoning: false,
            supports_prompt_cache: matches!(
                provider.wire_family,
                WireFamily::AnthropicMessages
                    | WireFamily::OpenAiResponses
                    | WireFamily::AwsBedrockConverse
                    | WireFamily::GoogleGemini
            ),
            wire_override,
        });
    if wire_override.is_some() {
        model.wire_override = wire_override;
    }
    apply_omp_model_fields(model, obj);
}

fn apply_omp_model_fields(model: &mut ModelSpec, obj: &serde_json::Map<String, Value>) {
    if let Some(name) = obj.get("name").and_then(Value::as_str)
        && !name.trim().is_empty()
    {
        model.name = name.trim().to_string();
    }
    if let Some(cw) = obj
        .get("contextWindow")
        .or_else(|| obj.get("context_window"))
        .and_then(Value::as_u64)
        .filter(|&w| w > 0)
    {
        model.context_window = cw;
    }
    if let Some(mt) = obj
        .get("maxTokens")
        .or_else(|| obj.get("max_output_tokens"))
        .and_then(Value::as_u64)
        .filter(|&w| w > 0)
    {
        model.max_output_tokens = mt;
    }
    if let Some(r) = obj.get("reasoning").and_then(Value::as_bool) {
        model.supports_reasoning = r;
    } else if obj.get("thinking").is_some() {
        model.supports_reasoning = true;
    }
    if let Some(st) = obj
        .get("supportsTools")
        .or_else(|| obj.get("tool_call"))
        .and_then(Value::as_bool)
    {
        model.supports_tools = st;
    }
    if let Some(inputs) = obj.get("input").and_then(Value::as_array) {
        let mods: Vec<&str> = inputs.iter().filter_map(Value::as_str).collect();
        if !mods.is_empty() {
            model.modalities.text = mods.contains(&"text");
            model.modalities.image = mods.contains(&"image");
            model.modalities.pdf = mods.contains(&"pdf");
            model.modalities.audio = mods.contains(&"audio");
        }
    }
    if let Some(cost) = obj.get("cost").and_then(Value::as_object) {
        if let Some(v) = cost.get("input").and_then(Value::as_f64) {
            model.cost.input_per_m = v;
        }
        if let Some(v) = cost.get("output").and_then(Value::as_f64) {
            model.cost.output_per_m = v;
        }
        if let Some(v) = cost
            .get("cacheRead")
            .or_else(|| cost.get("cache_read"))
            .and_then(Value::as_f64)
        {
            model.cost.cache_read_per_m = v;
        }
        if let Some(v) = cost
            .get("cacheWrite")
            .or_else(|| cost.get("cache_write"))
            .and_then(Value::as_f64)
        {
            model.cost.cache_write_per_m = v;
        }
    }
}

fn map_omp_api_to_wire(api: &str, pid: &str, base_url: &str) -> WireFamily {
    match api.trim().to_ascii_lowercase().as_str() {
        "anthropic-messages" => WireFamily::AnthropicMessages,
        "openai-responses" | "openai-codex-responses" => WireFamily::OpenAiResponses,
        "openai-completions" => WireFamily::OpenAiChatCompletions,
        "google-vertex" | "google-generative-ai" | "google-gemini-cli" => WireFamily::GoogleGemini,
        "bedrock-converse-stream" | "aws-bedrock" | "bedrock-converse" => {
            WireFamily::AwsBedrockConverse
        }
        "azure-openai-responses" | "azure-openai" => WireFamily::AzureOpenAi,
        _ => {
            if pid == "anthropic" || base_url.contains("anthropic") {
                WireFamily::AnthropicMessages
            } else if pid == "openai" || pid == "openai-codex" {
                WireFamily::OpenAiResponses
            } else if pid == "google-vertex"
                || pid == "google"
                || pid == "google-ai-ultra"
                || base_url.contains("aiplatform.googleapis.com")
            {
                WireFamily::GoogleGemini
            } else if pid.contains("bedrock") || base_url.contains("bedrock") {
                WireFamily::AwsBedrockConverse
            } else if pid.contains("azure") {
                WireFamily::AzureOpenAi
            } else {
                WireFamily::OpenAiChatCompletions
            }
        }
    }
}

fn map_omp_auth_kind(pid: &str, auth: &str, api: &str, is_local_url: bool) -> ProviderAuthKind {
    if pid == "google-vertex" || api == "google-vertex" {
        return ProviderAuthKind::GoogleAdc;
    }
    if pid == "amazon-bedrock" || (pid.contains("bedrock") && auth != "api_key") {
        return ProviderAuthKind::AwsSigV4;
    }
    if is_local_url || auth == "none" {
        return ProviderAuthKind::LocalNone;
    }
    match auth {
        "oauth" => ProviderAuthKind::OAuthOrApiKey,
        "api_key" | "apikey" => ProviderAuthKind::ApiKey,
        _ if pid == "anthropic"
            || pid == "openai"
            || pid == "openai-codex"
            || pid == "google-ai-ultra" =>
        {
            ProviderAuthKind::OAuthOrApiKey
        }
        _ => ProviderAuthKind::ApiKey,
    }
}

fn prettify_provider_name(pid: &str) -> String {
    pid.split('-')
        .map(|part| {
            let mut ch = part.chars();
            match ch.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), ch.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(dead_code)]
fn _home_path(rel: &str) -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(rel))
}

/// OAuth token & refresh metadata for an HTTP/SSE MCP server imported read-only from
/// `~/.omp/agent/agent.db` (`mcp_oauth:*`) or `~/.pi/agent/mcp-auth.json`.
#[derive(Debug, Clone)]
pub struct McpOAuthRecord {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_secs: Option<u64>,
    pub token_url: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

fn normalize_mcp_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Looks up an existing MCP OAuth token for `server_url` from `~/.omp/agent/agent.db`
/// or `~/.pi/agent/mcp-auth.json` (read-only, never mutates foreign stores).
pub fn load_mcp_oauth_for_url(server_url: &str) -> Option<McpOAuthRecord> {
    let target = normalize_mcp_url(server_url);
    if target.is_empty() {
        return None;
    }
    let home = dirs::home_dir()?;

    // 1. Prefer active, non-disabled OMP `agent.db` MCP OAuth row
    if let Some(rec) = load_mcp_oauth_from_omp_db(
        &home.join(".omp").join("agent").join("agent.db"),
        &target,
    ) {
        return Some(rec);
    }

    // 2. Fall back to `~/.pi/agent/mcp-auth.json`
    if let Some(rec) = load_mcp_oauth_from_pi_json(
        &home.join(".pi").join("agent").join("mcp-auth.json"),
        &target,
    ) {
        return Some(rec);
    }

    None
}

fn load_mcp_oauth_from_omp_db(db_path: &Path, normalized_target: &str) -> Option<McpOAuthRecord> {
    if !db_path.is_file() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT provider, data FROM auth_credentials \
             WHERE provider LIKE 'mcp_oauth:%' AND disabled_cause IS NULL AND salt IS NULL \
             ORDER BY updated_at DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?;

    for (provider, data_json) in rows.flatten() {
        let Some(url_start) = provider.find("https://").or_else(|| provider.find("http://")) else {
            continue;
        };
        let row_url = normalize_mcp_url(&provider[url_start..]);
        if row_url != normalized_target {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(&data_json) else {
            continue;
        };
        let Some(access) = val
            .get("access")
            .or_else(|| val.get("access_token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let refresh = val
            .get("refresh")
            .or_else(|| val.get("refresh_token"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let expires_raw = val.get("expires").and_then(Value::as_u64);
        let expires_at_secs =
            expires_raw.map(|e| if e > 10_000_000_000 { e / 1000 } else { e });
        let token_url = val
            .get("tokenUrl")
            .or_else(|| val.get("token_url"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let client_id = val
            .get("clientId")
            .or_else(|| val.get("client_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let client_secret = val
            .get("clientSecret")
            .or_else(|| val.get("client_secret"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some(McpOAuthRecord {
            access_token: access.to_string(),
            refresh_token: refresh,
            expires_at_secs,
            token_url,
            client_id,
            client_secret,
        });
    }
    None
}

fn load_mcp_oauth_from_pi_json(path: &Path, normalized_target: &str) -> Option<McpOAuthRecord> {
    let raw = std::fs::read_to_string(path).ok()?;
    let Value::Object(map) = serde_json::from_str::<Value>(&raw).ok()? else {
        return None;
    };
    for (key, entry) in map {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let entry_url = obj
            .get("serverUrl")
            .and_then(Value::as_str)
            .or_else(|| key.split_once('|').map(|(_, u)| u))
            .unwrap_or("");
        if normalize_mcp_url(entry_url) != normalized_target {
            continue;
        }
        let tokens = obj.get("tokens").and_then(Value::as_object)?;
        let access = tokens
            .get("access_token")
            .or_else(|| tokens.get("accessToken"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let refresh = tokens
            .get("refresh_token")
            .or_else(|| tokens.get("refreshToken"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let expires_raw = obj.get("tokensExpireAt").and_then(Value::as_u64);
        let expires_at_secs =
            expires_raw.map(|e| if e > 10_000_000_000 { e / 1000 } else { e });
        let token_url = entry
            .pointer("/discovery/authorizationServerMetadata/token_endpoint")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let client_id = entry
            .pointer("/clientInformation/client_id")
            .or_else(|| obj.get("clientId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let client_secret = entry
            .pointer("/clientInformation/client_secret")
            .or_else(|| obj.get("clientSecret"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return Some(McpOAuthRecord {
            access_token: access.to_string(),
            refresh_token: refresh,
            expires_at_secs,
            token_url,
            client_id,
            client_secret,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omp_models_yml_with_anchors_overrides_and_local_providers() {
        let yaml = r#"
providers:
  anthropic:
    baseUrl: https://api.anthropic.com
    api: anthropic-messages
    auth: oauth
    modelOverrides:
      claude-sonnet-5-6:
        contextWindow: 1000000
    models:
      - id: claude-opus-5-6
        name: Claude Opus 5.6
        reasoning: true
        contextWindow: 1000000
        maxTokens: 32000
        cost: { input: 4, output: 20, cacheRead: 0.2, cacheWrite: 5 }
  google-vertex:
    baseUrl: https://aiplatform.googleapis.com
    auth: none
    models:
      - id: gemini-helium
        name: Gemini Helium (Vertex)
        api: google-vertex
        reasoning: true
        contextWindow: 1048576
  amazon-bedrock:
    modelOverrides:
      us.anthropic.claude-sonnet-5-6: &bedrock-5-6
        reasoning: true
        contextWindow: 1000000
      us.anthropic.claude-opus-5-6: *bedrock-5-6
  fermion:
    baseUrl: http://127.0.0.1:18081/v1
    api: openai-completions
    auth: none
    models:
      - id: neutrino-2
        name: Neutrino 2 (Fermion Local)
        contextWindow: 131072
"#;
        let mut cat = ModelCatalog::load_offline().unwrap();
        merge_models_doc_str(&mut cat, yaml, true).unwrap();

        assert!(cat.configured_providers.contains("fermion"));
        assert!(cat.configured_providers.contains("google-vertex"));
        let (_, opus56) = cat.resolve("anthropic/claude-opus-5-6").unwrap();
        assert_eq!(opus56.context_window, 1_000_000);
        assert_eq!(opus56.cost.input_per_m, 4.0);

        let (gv, hel) = cat.resolve("google-vertex/gemini-helium").unwrap();
        assert_eq!(gv.auth_kind, ProviderAuthKind::GoogleAdc);
        assert_eq!(hel.context_window, 1_048_576);

        let (_, bed_opus) = cat
            .resolve("amazon-bedrock/us.anthropic.claude-opus-5-6")
            .unwrap();
        assert_eq!(bed_opus.context_window, 1_000_000);

        let (ferm, n2) = cat.resolve("fermion/neutrino-2").unwrap();
        assert!(ferm.is_local);
        assert_eq!(ferm.auth_kind, ProviderAuthKind::LocalNone);
        assert_eq!(n2.name, "Neutrino 2 (Fermion Local)");
    }

    #[test]
    fn parses_omp_config_yml_roles_and_disabled_providers() {
        let yaml = r#"
modelRoles:
  default: google-vertex/gemini-helium:xhigh
  task: openai/gpt-6.3-astra:high
  smol: anthropic/claude-haiku-5-5:auto
defaultThinkingLevel: medium
disabledProviders:
  - openrouter
  - xai
"#;
        let hints = parse_omp_config_yml(yaml);
        assert_eq!(hints.default_provider.as_deref(), Some("google-vertex"));
        assert_eq!(hints.default_model.as_deref(), Some("gemini-helium"));
        assert_eq!(hints.default_effort.as_deref(), Some("xhigh"));
        assert!(hints.disabled_providers.contains("openrouter"));
        assert!(hints.disabled_providers.contains("xai"));
    }
}
