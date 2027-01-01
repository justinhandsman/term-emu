//! Unified 6-strategy `AuthManager` bridging TermEmu's Keychain-encrypted `SecretsVault`,
//! `~/.emu/auth.json` (`0600`), environment variables, OAuth PKCE/Device-Code, AWS SigV4,
//! Google Vertex ADC, Azure Entra, zero-auth local servers, AND read-only auto-imported
//! credentials from existing user setups (`~/.omp/agent/`, `~/.pi/agent/`, `~/.codex/`).

pub mod aws_sigv4;
pub mod azure_entra;
pub mod google_adc;
pub mod oauth;

use crate::auth::aws_sigv4::{
    AwsCredentials, has_aws_profile_configured, resolve_aws_credentials_with_env,
};
use crate::auth::azure_entra::{AzureAuthConfig, resolve_azure_auth};
use crate::auth::google_adc::{GoogleVertexAuth, resolve_vertex_auth_with_env};
use crate::auth::oauth::{
    StoredOAuthToken, exchange_github_copilot_session, find_oauth_descriptor, now_unix_secs,
    refresh_oauth_token,
};
use crate::catalog::{ProviderAuthKind, ProviderSpec};
use crate::ecosystem::{EcosystemAuthBundle, ImportedSecret, execute_key_command};
use crate::types::{LlmError, LlmErrorKind};
use anyhow::{Context, Result};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthStoreFile {
    #[serde(default)]
    pub api_keys: BTreeMap<String, String>,
    #[serde(default)]
    pub oauth: BTreeMap<String, StoredOAuthToken>,
}

#[derive(Debug, Clone)]
pub enum ResolvedAuth {
    ApiKey {
        key: String,
        is_oauth: bool,
        account_id: Option<String>,
    },
    AwsSigV4(AwsCredentials),
    GoogleVertex(GoogleVertexAuth),
    Azure(AzureAuthConfig),
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderAuthStatus {
    pub provider_id: String,
    pub connected: bool,
    pub source: String,
}

pub struct AuthManager {
    auth_path: PathBuf,
    store: RwLock<AuthStoreFile>,
    vault_env_cache: RwLock<BTreeMap<String, String>>,
    ecosystem: RwLock<EcosystemAuthBundle>,
    cmd_key_cache: RwLock<BTreeMap<String, String>>,
    session_overrides: RwLock<BTreeMap<String, String>>,
}

impl AuthManager {
    pub fn load_default() -> Self {
        let auth_path = dirs::home_dir()
            .map(|h| h.join(".emu").join("auth.json"))
            .unwrap_or_else(|| PathBuf::from(".emu/auth.json"));
        Self::load_from_path(auth_path)
    }

    pub fn load_from_path(auth_path: PathBuf) -> Self {
        let store = std::fs::read_to_string(&auth_path)
            .ok()
            .and_then(|s| serde_json::from_str::<AuthStoreFile>(&s).ok())
            .unwrap_or_default();
        let mgr = Self {
            auth_path,
            store: RwLock::new(store),
            vault_env_cache: RwLock::new(BTreeMap::new()),
            ecosystem: RwLock::new(EcosystemAuthBundle::default()),
            cmd_key_cache: RwLock::new(BTreeMap::new()),
            session_overrides: RwLock::new(BTreeMap::new()),
        };
        mgr.reload_vault_cache();
        mgr
    }

    /// Hot-reloads API keys from TermEmu's encrypted `SecretsVault`, `~/.emu/auth.json`,
    /// and existing ecosystem configs (`~/.omp/agent/`, `~/.pi/agent/`, `~/.codex/`)
    /// without restarting any active session (`_emu/auth/update`).
    pub fn reload_vault_cache(&self) {
        if let Ok(text) = std::fs::read_to_string(&self.auth_path)
            && let Ok(parsed) = serde_json::from_str::<AuthStoreFile>(&text)
        {
            *self.store.write() = parsed;
        }
        let vault_vars = term_core::secrets::collect_agent_env_vars();
        let mut cache = self.vault_env_cache.write();
        cache.clear();
        for (k, v) in vault_vars {
            cache.insert(k, v);
        }
        *self.ecosystem.write() = EcosystemAuthBundle::load_default();
        self.cmd_key_cache.write().clear();
    }

    pub fn set_session_override(&self, provider_id: impl Into<String>, key: impl Into<String>) {
        self.session_overrides
            .write()
            .insert(provider_id.into(), key.into());
    }

    pub fn save_api_key(&self, provider_id: &str, env_var: Option<&str>, key: &str) -> Result<()> {
        {
            let mut store = self.store.write();
            store
                .api_keys
                .insert(provider_id.to_string(), key.trim().to_string());
            self.persist_store_locked(&store)?;
        }
        if let Some(var) = env_var {
            let _ = term_core::secrets::save_agent_api_key(var, provider_id, key.trim());
        }
        self.reload_vault_cache();
        Ok(())
    }

    pub fn save_oauth_token(&self, provider_id: &str, token: StoredOAuthToken) -> Result<()> {
        let mut store = self.store.write();
        store.oauth.insert(provider_id.to_string(), token);
        self.persist_store_locked(&store)
    }

    pub fn logout(&self, provider_id: &str) -> Result<()> {
        let mut store = self.store.write();
        store.api_keys.remove(provider_id);
        store.oauth.remove(provider_id);
        self.persist_store_locked(&store)
    }

    /// Returns all known non-empty secret strings so `emu_tools` can redact them from tool outputs.
    pub fn collect_secret_values_for_redaction(&self) -> Vec<String> {
        let mut secrets = Vec::new();
        {
            let store = self.store.read();
            for v in store.api_keys.values() {
                if v.len() >= 8 {
                    secrets.push(v.clone());
                }
            }
            for t in store.oauth.values() {
                if t.access_token.len() >= 8 {
                    secrets.push(t.access_token.clone());
                }
                if let Some(ref rt) = t.refresh_token
                    && rt.len() >= 8
                {
                    secrets.push(rt.clone());
                }
            }
        }
        for v in self.vault_env_cache.read().values() {
            if v.len() >= 8 {
                secrets.push(v.clone());
            }
        }
        for sec in self.ecosystem.read().secrets.values() {
            match sec {
                ImportedSecret::ApiKey { key, .. } if key.len() >= 8 => secrets.push(key.clone()),
                ImportedSecret::OAuth { token, .. } => {
                    if token.access_token.len() >= 8 {
                        secrets.push(token.access_token.clone());
                    }
                    if let Some(ref rt) = token.refresh_token
                        && rt.len() >= 8
                    {
                        secrets.push(rt.clone());
                    }
                }
                _ => {}
            }
        }
        for v in self.cmd_key_cache.read().values() {
            if v.len() >= 8 {
                secrets.push(v.clone());
            }
        }
        secrets
    }

    fn effective_env_for(&self, provider_id: &str) -> BTreeMap<String, String> {
        let eco = self.ecosystem.read();
        let mut map = eco.env_vars.clone();
        if let Some(penv) = eco.provider_env.get(provider_id) {
            for (k, v) in penv {
                map.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in self.vault_env_cache.read().iter() {
            map.insert(k.clone(), v.clone());
        }
        map
    }

    pub fn status_for_provider(&self, provider: &ProviderSpec) -> ProviderAuthStatus {
        if provider.is_local || provider.auth_kind == ProviderAuthKind::LocalNone {
            return ProviderAuthStatus {
                provider_id: provider.id.clone(),
                connected: !provider.models.is_empty(),
                source: "local".into(),
            };
        }
        if self.session_overrides.read().contains_key(&provider.id) {
            return ProviderAuthStatus {
                provider_id: provider.id.clone(),
                connected: true,
                source: "session".into(),
            };
        }
        {
            let store = self.store.read();
            if store.oauth.contains_key(&provider.id) {
                return ProviderAuthStatus {
                    provider_id: provider.id.clone(),
                    connected: true,
                    source: "oauth".into(),
                };
            }
            if store.api_keys.contains_key(&provider.id) {
                return ProviderAuthStatus {
                    provider_id: provider.id.clone(),
                    connected: true,
                    source: "auth_file".into(),
                };
            }
        }
        {
            let vault = self.vault_env_cache.read();
            for env_var in &provider.env_vars {
                if vault.contains_key(env_var) {
                    return ProviderAuthStatus {
                        provider_id: provider.id.clone(),
                        connected: true,
                        source: format!("vault:{env_var}"),
                    };
                }
            }
        }
        for env_var in &provider.env_vars {
            if std::env::var(env_var)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .is_some()
            {
                return ProviderAuthStatus {
                    provider_id: provider.id.clone(),
                    connected: true,
                    source: format!("env:{env_var}"),
                };
            }
        }
        {
            let eco = self.ecosystem.read();
            if let Some(sec) = eco.secrets.get(&provider.id) {
                let source = match sec {
                    ImportedSecret::ApiKey { source, .. }
                    | ImportedSecret::ShellCommand { source, .. }
                    | ImportedSecret::OAuth { source, .. } => source.clone(),
                };
                return ProviderAuthStatus {
                    provider_id: provider.id.clone(),
                    connected: true,
                    source,
                };
            }
        }
        let extra_env = self.effective_env_for(&provider.id);
        match provider.auth_kind {
            ProviderAuthKind::AwsSigV4 if has_aws_profile_configured(&extra_env) => {
                return ProviderAuthStatus {
                    provider_id: provider.id.clone(),
                    connected: true,
                    source: "aws_profile".into(),
                };
            }
            ProviderAuthKind::GoogleAdc
                if std::env::var("GOOGLE_CLOUD_PROJECT").is_ok()
                    || extra_env.contains_key("GOOGLE_CLOUD_PROJECT")
                    || dirs::home_dir()
                        .map(|h| {
                            h.join(".config/gcloud/application_default_credentials.json")
                                .exists()
                        })
                        .unwrap_or(false) =>
            {
                return ProviderAuthStatus {
                    provider_id: provider.id.clone(),
                    connected: true,
                    source: "google_adc".into(),
                };
            }
            _ => {}
        }
        ProviderAuthStatus {
            provider_id: provider.id.clone(),
            connected: false,
            source: "unconfigured".into(),
        }
    }

    /// Resolves live credentials for a request, automatically refreshing expired OAuth tokens
    /// and honoring existing OMP/Pi/Codex/Vault/env credentials.
    pub async fn resolve_for_provider(
        &self,
        provider: &ProviderSpec,
    ) -> std::result::Result<ResolvedAuth, LlmError> {
        if provider.is_local || provider.auth_kind == ProviderAuthKind::LocalNone {
            return Ok(ResolvedAuth::None);
        }

        if let Some(key) = self.session_overrides.read().get(&provider.id).cloned() {
            return Ok(ResolvedAuth::ApiKey {
                key,
                is_oauth: false,
                account_id: None,
            });
        }

        let extra_env = self.effective_env_for(&provider.id);

        match provider.auth_kind {
            ProviderAuthKind::AwsSigV4 => {
                // Support Bedrock Bearer API key override (e.g. `aira-bedrock` in ~/.pi/agent/auth.json)
                if let Some(key) = self.resolve_api_key_with_ecosystem(provider) {
                    return Ok(ResolvedAuth::ApiKey {
                        key,
                        is_oauth: false,
                        account_id: None,
                    });
                }
                let creds = resolve_aws_credentials_with_env(&extra_env)
                    .map_err(|e| LlmError::new(LlmErrorKind::AuthMissing, e.to_string()))?;
                return Ok(ResolvedAuth::AwsSigV4(creds));
            }
            ProviderAuthKind::GoogleAdc => {
                let auth = resolve_vertex_auth_with_env(&extra_env)
                    .await
                    .map_err(|e| LlmError::new(LlmErrorKind::AuthMissing, e.to_string()))?;
                return Ok(ResolvedAuth::GoogleVertex(auth));
            }
            ProviderAuthKind::AzureEntra => {
                let vault_key = self.resolve_api_key_with_ecosystem(provider);
                let cfg = resolve_azure_auth(vault_key)
                    .await
                    .map_err(|e| LlmError::new(LlmErrorKind::AuthMissing, e.to_string()))?;
                return Ok(ResolvedAuth::Azure(cfg));
            }
            _ => {}
        }

        // 1. Stored Emu OAuth tokens first
        let maybe_oauth = self.store.read().oauth.get(&provider.id).cloned();
        if let Some(mut tok) = maybe_oauth {
            let now = now_unix_secs();
            if tok.is_expired(now)
                && let (Some(rt), Some(desc)) =
                    (tok.refresh_token.clone(), find_oauth_descriptor(&provider.id))
                && let Ok(refreshed) = refresh_oauth_token(desc.token_url, desc.client_id, &rt).await
            {
                tok = refreshed;
                let _ = self.save_oauth_token(&provider.id, tok.clone());
            }
            if provider.id == "github-copilot" {
                let needs_exchange = tok.session_token.is_none()
                    || tok
                        .session_expires_at_secs
                        .map(|exp| now + 60 >= exp)
                        .unwrap_or(true);
                if needs_exchange
                    && let Ok((sess, exp)) =
                        exchange_github_copilot_session(&tok.access_token).await
                {
                    tok.session_token = Some(sess);
                    tok.session_expires_at_secs = Some(exp);
                    let _ = self.save_oauth_token(&provider.id, tok.clone());
                }
                if let Some(sess) = tok.session_token {
                    return Ok(ResolvedAuth::ApiKey {
                        key: sess,
                        is_oauth: true,
                        account_id: None,
                    });
                }
            }
            return Ok(ResolvedAuth::ApiKey {
                key: tok.access_token,
                is_oauth: true,
                account_id: None,
            });
        }

        // 2. Ecosystem OAuth tokens (`~/.omp/agent/agent.db`, `~/.pi/agent/auth.json`, `~/.codex/auth.json`)
        let imported = self.ecosystem.read().secrets.get(&provider.id).cloned();
        if let Some(ImportedSecret::OAuth {
            mut token,
            account_id,
            ..
        }) = imported
        {
            let now = now_unix_secs();
            let oauth_lookup_id = if provider.id == "openai-codex" {
                "openai"
            } else {
                provider.id.as_str()
            };
            if token.is_expired(now)
                && let (Some(rt), Some(desc)) = (
                    token.refresh_token.clone(),
                    find_oauth_descriptor(oauth_lookup_id),
                )
                && let Ok(refreshed) = refresh_oauth_token(desc.token_url, desc.client_id, &rt).await
            {
                token = refreshed;
                let _ = self.save_oauth_token(&provider.id, token.clone());
            }
            return Ok(ResolvedAuth::ApiKey {
                key: token.access_token,
                is_oauth: true,
                account_id,
            });
        }

        // 3. API keys (Emu store -> Vault -> Env -> OMP/Pi auth -> `!command` script)
        if let Some(key) = self.resolve_api_key_with_ecosystem(provider) {
            let is_oauth = provider.id == "anthropic" && key.starts_with("sk-ant-oat");
            return Ok(ResolvedAuth::ApiKey {
                key,
                is_oauth,
                account_id: None,
            });
        }

        Err(LlmError::new(
            LlmErrorKind::AuthMissing,
            format!(
                "No credentials found for provider `{}`. Run `emu login {}` or set {}.",
                provider.id,
                provider.id,
                provider.env_vars.join(" / ")
            ),
        ))
    }

    fn resolve_api_key_with_ecosystem(&self, provider: &ProviderSpec) -> Option<String> {
        if let Some(k) = self.find_api_key_sync(provider) {
            return Some(k);
        }
        let imported = self.ecosystem.read().secrets.get(&provider.id).cloned()?;
        match imported {
            ImportedSecret::ApiKey { key, .. } => Some(key),
            ImportedSecret::ShellCommand { command, .. } => {
                if let Some(cached) = self.cmd_key_cache.read().get(&provider.id).cloned() {
                    return Some(cached);
                }
                if let Ok(resolved) = execute_key_command(&command) {
                    self.cmd_key_cache
                        .write()
                        .insert(provider.id.clone(), resolved.clone());
                    return Some(resolved);
                }
                None
            }
            ImportedSecret::OAuth { .. } => None,
        }
    }

    fn find_api_key_sync(&self, provider: &ProviderSpec) -> Option<String> {
        if let Some(k) = self.store.read().api_keys.get(&provider.id)
            && !k.trim().is_empty()
        {
            return Some(k.trim().to_string());
        }
        {
            let vault = self.vault_env_cache.read();
            for var in &provider.env_vars {
                if let Some(k) = vault.get(var)
                    && !k.trim().is_empty()
                {
                    return Some(k.trim().to_string());
                }
            }
            if provider.id == "anthropic"
                && let Some(k) = vault.get("ANTHROPIC_OAUTH_TOKEN")
            {
                return Some(k.trim().to_string());
            }
        }
        for var in &provider.env_vars {
            if let Ok(k) = std::env::var(var)
                && !k.trim().is_empty()
            {
                return Some(k.trim().to_string());
            }
        }
        if provider.id == "anthropic"
            && let Ok(k) = std::env::var("ANTHROPIC_OAUTH_TOKEN")
            && !k.trim().is_empty()
        {
            return Some(k.trim().to_string());
        }
        None
    }

    fn persist_store_locked(&self, store: &AuthStoreFile) -> Result<()> {
        if let Some(parent) = self.auth_path.parent() {
            std::fs::create_dir_all(parent).context("creating ~/.emu directory")?;
        }
        let tmp = self.auth_path.with_extension("json.tmp");
        let data = serde_json::to_string_pretty(store)?;
        std::fs::write(&tmp, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.auth_path)?;
        Ok(())
    }
}
