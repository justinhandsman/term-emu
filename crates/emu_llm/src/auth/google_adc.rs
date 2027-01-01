//! Google Cloud Application Default Credentials (ADC) token resolver for Vertex AI.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct GoogleVertexAuth {
    pub access_token: String,
    pub project_id: String,
    pub location: String,
}

#[derive(Debug, Deserialize)]
struct AuthorizedUserAdc {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    #[serde(default)]
    quota_project_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenExchangeResponse {
    access_token: String,
}

fn env_or_map(key: &str, extra: &BTreeMap<String, String>) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| extra.get(key).cloned().filter(|s| !s.trim().is_empty()))
}

pub async fn resolve_vertex_auth() -> Result<GoogleVertexAuth> {
    resolve_vertex_auth_with_env(&BTreeMap::new()).await
}

/// Resolves a short-lived Google OAuth2 bearer token + project/region for Vertex AI:
/// 1. `GOOGLE_VERTEX_ACCESS_TOKEN` env override
/// 2. `~/.config/gcloud/application_default_credentials.json` (or `GOOGLE_APPLICATION_CREDENTIALS`)
///    authorized_user refresh-token exchange
/// 3. `gcloud auth application-default print-access-token` CLI fallback
pub async fn resolve_vertex_auth_with_env(
    extra_env: &BTreeMap<String, String>,
) -> Result<GoogleVertexAuth> {
    let location = env_or_map("GOOGLE_CLOUD_LOCATION", extra_env)
        .or_else(|| env_or_map("VERTEX_LOCATION", extra_env))
        .unwrap_or_else(|| "us-central1".to_string());

    let mut project_id = env_or_map("GOOGLE_CLOUD_PROJECT", extra_env)
        .or_else(|| env_or_map("GCLOUD_PROJECT", extra_env))
        .or_else(|| env_or_map("VERTEX_PROJECT", extra_env));

    if let Some(tok) = env_or_map("GOOGLE_VERTEX_ACCESS_TOKEN", extra_env) {
        return Ok(GoogleVertexAuth {
            access_token: tok.trim().to_string(),
            project_id: project_id.context("GOOGLE_CLOUD_PROJECT required for Vertex AI")?,
            location,
        });
    }

    let adc_path = env_or_map("GOOGLE_APPLICATION_CREDENTIALS", extra_env)
        .map(PathBuf::from)
        .or_else(|| {
            dirs::home_dir().map(|h| {
                h.join(".config")
                    .join("gcloud")
                    .join("application_default_credentials.json")
            })
        });

    if let Some(path) = adc_path
        && let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(adc) = serde_json::from_str::<AuthorizedUserAdc>(&raw)
    {
        if project_id.is_none() {
            project_id = adc.quota_project_id;
        }
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()?;
        let resp = client
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("client_id", adc.client_id.as_str()),
                ("client_secret", adc.client_secret.as_str()),
                ("refresh_token", adc.refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .context("refreshing Google ADC OAuth token")?;
        if resp.status().is_success() {
            let parsed: TokenExchangeResponse = resp.json().await?;
            return Ok(GoogleVertexAuth {
                access_token: parsed.access_token,
                project_id: project_id.context(
                    "Set GOOGLE_CLOUD_PROJECT (or quota_project_id in ADC) for Vertex AI",
                )?,
                location,
            });
        }
    }

    // Fallback to `gcloud auth application-default print-access-token`
    let output = tokio::process::Command::new("gcloud")
        .args(["auth", "application-default", "print-access-token"])
        .env("PATH", term_core::sandbox::enriched_agent_path())
        .output()
        .await
        .context("Google ADC file missing and `gcloud` CLI unavailable")?;
    if !output.status.success() {
        anyhow::bail!(
            "gcloud ADC failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(GoogleVertexAuth {
        access_token: token,
        project_id: project_id.context("GOOGLE_CLOUD_PROJECT required for Vertex AI")?,
        location,
    })
}
