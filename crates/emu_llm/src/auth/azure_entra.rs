//! Azure OpenAI & Azure AI Foundry authentication (API key + Entra ID bearer token).

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub enum AzureCredential {
    ApiKey(String),
    EntraBearer(String),
}

#[derive(Debug, Clone)]
pub struct AzureAuthConfig {
    pub endpoint: String,
    pub api_version: String,
    pub credential: AzureCredential,
}

#[derive(Debug, Deserialize)]
struct EntraTokenResponse {
    access_token: String,
}

pub async fn resolve_azure_auth(vault_api_key: Option<String>) -> Result<AzureAuthConfig> {
    let endpoint = std::env::var("AZURE_OPENAI_ENDPOINT")
        .or_else(|_| std::env::var("AZURE_AI_FOUNDRY_ENDPOINT"))
        .context("AZURE_OPENAI_ENDPOINT is not set")?
        .trim()
        .trim_end_matches('/')
        .to_string();

    let api_version = std::env::var("AZURE_OPENAI_API_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "2025-03-01-preview".to_string());

    if let Some(k) = vault_api_key
        .or_else(|| std::env::var("AZURE_OPENAI_API_KEY").ok())
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(AzureAuthConfig {
            endpoint,
            api_version,
            credential: AzureCredential::ApiKey(k.trim().to_string()),
        });
    }

    // Entra ID client credentials flow
    if let (Ok(tenant), Ok(client_id), Ok(client_secret)) = (
        std::env::var("AZURE_TENANT_ID"),
        std::env::var("AZURE_CLIENT_ID"),
        std::env::var("AZURE_CLIENT_SECRET"),
    ) {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()?;
        let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
        let resp = client
            .post(&url)
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", client_id.as_str()),
                ("client_secret", client_secret.as_str()),
                ("scope", "https://cognitiveservices.azure.com/.default"),
            ])
            .send()
            .await
            .context("Azure Entra token exchange failed")?;
        if resp.status().is_success() {
            let parsed: EntraTokenResponse = resp.json().await?;
            return Ok(AzureAuthConfig {
                endpoint,
                api_version,
                credential: AzureCredential::EntraBearer(parsed.access_token),
            });
        }
    }

    // Fallback to `az account get-access-token`
    let output = tokio::process::Command::new("az")
        .args([
            "account",
            "get-access-token",
            "--resource",
            "https://cognitiveservices.azure.com",
            "--query",
            "accessToken",
            "-o",
            "tsv",
        ])
        .output()
        .await
        .context("Set AZURE_OPENAI_API_KEY or sign in with `az login`")?;
    if !output.status.success() {
        anyhow::bail!(
            "az account get-access-token failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(AzureAuthConfig {
        endpoint,
        api_version,
        credential: AzureCredential::EntraBearer(
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
        ),
    })
}
