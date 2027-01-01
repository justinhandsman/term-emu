//! Pluggable OAuth 2.0 PKCE (loopback callback) & RFC 8628 Device-Code flows
//! for developer subscriptions (Claude, OpenAI Codex, GitHub Copilot, Google, Vercel, OpenRouter).

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthFlowKind {
    PkceLoopback,
    DeviceCode,
}

#[derive(Debug, Clone)]
pub struct OAuthDescriptor {
    pub provider_id: &'static str,
    pub display_name: &'static str,
    pub flow: OAuthFlowKind,
    pub client_id: &'static str,
    pub authorize_url: &'static str,
    pub token_url: &'static str,
    pub device_code_url: Option<&'static str>,
    pub scopes: &'static str,
    pub redirect_path: &'static str,
}

pub const OAUTH_DESCRIPTORS: &[OAuthDescriptor] = &[
    OAuthDescriptor {
        provider_id: "anthropic",
        display_name: "Anthropic (Claude Pro/Max)",
        flow: OAuthFlowKind::PkceLoopback,
        client_id: "9d1c250a-e61b-44d9-88ed-5944d1962f5e",
        authorize_url: "https://claude.ai/oauth/authorize",
        token_url: "https://console.anthropic.com/v1/oauth/token",
        device_code_url: None,
        scopes: "org:create_api_key user:profile user:inference",
        redirect_path: "/callback",
    },
    OAuthDescriptor {
        provider_id: "openai",
        display_name: "OpenAI (ChatGPT / Codex)",
        flow: OAuthFlowKind::PkceLoopback,
        client_id: "app_EMoamEEZ73f0CkXaXp7hrann",
        authorize_url: "https://auth.openai.com/oauth/authorize",
        token_url: "https://auth.openai.com/oauth/token",
        device_code_url: None,
        scopes: "openid profile email offline_access",
        redirect_path: "/auth/callback",
    },
    OAuthDescriptor {
        provider_id: "github-copilot",
        display_name: "GitHub Copilot",
        flow: OAuthFlowKind::DeviceCode,
        client_id: "Iv1.b507a08c87ecfe98",
        authorize_url: "https://github.com/login/device",
        token_url: "https://github.com/login/oauth/access_token",
        device_code_url: Some("https://github.com/login/device/code"),
        scopes: "read:user",
        redirect_path: "/callback",
    },
    OAuthDescriptor {
        provider_id: "google",
        display_name: "Google (Gemini)",
        flow: OAuthFlowKind::PkceLoopback,
        client_id: "681255809395-oo8ft2oprdrnp9e3aqf6av3hmdib135j.apps.googleusercontent.com",
        authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
        token_url: "https://oauth2.googleapis.com/token",
        device_code_url: None,
        scopes: "https://www.googleapis.com/auth/cloud-platform openid email",
        redirect_path: "/oauth2callback",
    },
    OAuthDescriptor {
        provider_id: "openrouter",
        display_name: "OpenRouter",
        flow: OAuthFlowKind::PkceLoopback,
        client_id: "emu-cli",
        authorize_url: "https://openrouter.ai/auth",
        token_url: "https://openrouter.ai/api/v1/auth/keys",
        device_code_url: None,
        scopes: "",
        redirect_path: "/callback",
    },
    OAuthDescriptor {
        provider_id: "vercel",
        display_name: "Vercel AI Gateway",
        flow: OAuthFlowKind::DeviceCode,
        client_id: "emu-cli",
        authorize_url: "https://vercel.com/oauth/device",
        token_url: "https://api.vercel.com/login/oauth/token",
        device_code_url: Some("https://api.vercel.com/login/oauth/device"),
        scopes: "openid profile",
        redirect_path: "/callback",
    },
];

pub fn find_oauth_descriptor(provider_id: &str) -> Option<&'static OAuthDescriptor> {
    OAUTH_DESCRIPTORS.iter().find(|d| d.provider_id == provider_id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredOAuthToken {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Unix epoch seconds when `access_token` expires (if known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
    /// Optional provider-specific secondary token (e.g. GitHub Copilot short-lived bearer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_expires_at_secs: Option<u64>,
}

impl StoredOAuthToken {
    pub fn is_expired(&self, now_secs: u64) -> bool {
        self.expires_at_secs
            .map(|exp| now_secs + 60 >= exp)
            .unwrap_or(false)
    }
}

pub fn generate_pkce_pair() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hasher.finalize());
    (verifier, challenge)
}

pub fn generate_state() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Starts an ephemeral loopback HTTP callback listener (`127.0.0.1:0`) and returns
/// `(redirect_uri, code_future)` for PKCE OAuth flows.
pub async fn start_pkce_callback_listener(
    redirect_path: &str,
    expected_state: String,
) -> Result<(String, tokio::task::JoinHandle<Result<String>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("binding OAuth loopback callback")?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}{redirect_path}");

    let handle = tokio::spawn(async move {
        let (mut socket, _) =
            tokio::time::timeout(std::time::Duration::from_secs(300), listener.accept())
                .await
                .context("OAuth login timed out after 5 minutes")??;
        let mut buf = vec![0u8; 8192];
        let n = socket.read(&mut buf).await?;
        let req_str = String::from_utf8_lossy(&buf[..n]);
        let first_line = req_str.lines().next().unwrap_or("");
        let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("/");
        let parsed = url::Url::parse(&format!("http://127.0.0.1{path_and_query}"))?;

        let mut code = None;
        let mut state = None;
        let mut err = None;
        for (k, v) in parsed.query_pairs() {
            match k.as_ref() {
                "code" => code = Some(v.into_owned()),
                "state" => state = Some(v.into_owned()),
                "error" => err = Some(v.into_owned()),
                _ => {}
            }
        }

        let html = if err.is_none() && code.is_some() {
            "<html><body style='font-family:system-ui;padding:2rem'><h2>Signed in to Emu</h2><p>You can close this tab and return to TermEmu.</p></body></html>"
        } else {
            "<html><body style='font-family:system-ui;padding:2rem'><h2>Sign-in Failed</h2><p>Please check your terminal for details.</p></body></html>"
        };
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
            html.len()
        );
        let _ = socket.write_all(resp.as_bytes()).await;

        if let Some(e) = err {
            anyhow::bail!("OAuth authorization denied: {e}");
        }
        if !expected_state.is_empty() && state.as_deref() != Some(expected_state.as_str()) {
            anyhow::bail!("OAuth state mismatch");
        }
        code.context("missing authorization code in OAuth callback")
    });

    Ok((redirect_uri, handle))
}

pub fn build_authorize_url(
    desc: &OAuthDescriptor,
    redirect_uri: &str,
    code_challenge: &str,
    state: &str,
) -> Result<String> {
    let mut u = url::Url::parse(desc.authorize_url)?;
    if desc.provider_id == "openrouter" {
        u.query_pairs_mut()
            .append_pair("callback_url", redirect_uri)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        return Ok(u.to_string());
    }
    u.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", desc.client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state);
    if !desc.scopes.is_empty() {
        u.query_pairs_mut().append_pair("scope", desc.scopes);
    }
    Ok(u.to_string())
}

#[derive(Debug, Deserialize)]
struct OAuthTokenPayload {
    #[serde(alias = "key")]
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    token_type: Option<String>,
}

pub async fn exchange_pkce_code(
    token_url: &str,
    client_id: &str,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
    is_openrouter: bool,
) -> Result<StoredOAuthToken> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let resp = if is_openrouter {
        client
            .post(token_url)
            .json(&serde_json::json!({
                "code": code,
                "code_verifier": code_verifier,
                "code_challenge_method": "S256"
            }))
            .send()
            .await?
    } else {
        client
            .post(token_url)
            .header("Accept", "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", client_id),
                ("code", code),
                ("code_verifier", code_verifier),
                ("redirect_uri", redirect_uri),
            ])
            .send()
            .await?
    };

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("OAuth token exchange HTTP {status}: {body}");
    }
    let payload: OAuthTokenPayload = resp.json().await?;
    let now_secs = now_unix_secs();
    Ok(StoredOAuthToken {
        access_token: payload.access_token,
        refresh_token: payload.refresh_token,
        expires_at_secs: payload.expires_in.map(|d| now_secs + d),
        token_type: payload.token_type,
        session_token: None,
        session_expires_at_secs: None,
    })
}

pub async fn refresh_oauth_token(
    token_url: &str,
    client_id: &str,
    refresh_token: &str,
) -> Result<StoredOAuthToken> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let resp = client
        .post(token_url)
        .header("Accept", "application/json")
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh_token),
        ])
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("OAuth token refresh HTTP {status}: {body}");
    }
    let payload: OAuthTokenPayload = resp.json().await?;
    let now_secs = now_unix_secs();
    Ok(StoredOAuthToken {
        access_token: payload.access_token,
        refresh_token: payload
            .refresh_token
            .or_else(|| Some(refresh_token.to_string())),
        expires_at_secs: payload.expires_in.map(|d| now_secs + d),
        token_type: payload.token_type,
        session_token: None,
        session_expires_at_secs: None,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceCodePrompt {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default = "default_expires")]
    pub expires_in: u64,
}

fn default_interval() -> u64 {
    5
}
fn default_expires() -> u64 {
    900
}

pub async fn start_device_code_flow(desc: &OAuthDescriptor) -> Result<DeviceCodePrompt> {
    let url = desc
        .device_code_url
        .context("provider does not support device code flow")?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let resp = client
        .post(url)
        .header("Accept", "application/json")
        .form(&[("client_id", desc.client_id), ("scope", desc.scopes)])
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("device code request HTTP {status}: {body}");
    }
    Ok(resp.json().await?)
}

pub async fn poll_device_code_token(
    desc: &OAuthDescriptor,
    prompt: &DeviceCodePrompt,
) -> Result<StoredOAuthToken> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(prompt.expires_in);
    let mut interval = std::time::Duration::from_secs(prompt.interval.max(2));

    loop {
        if tokio::time::Instant::now() >= deadline {
            anyhow::bail!("device authorization expired");
        }
        tokio::time::sleep(interval).await;
        let resp = client
            .post(desc.token_url)
            .header("Accept", "application/json")
            .form(&[
                ("client_id", desc.client_id),
                ("device_code", prompt.device_code.as_str()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await?;
        let val: serde_json::Value = resp.json().await?;
        if let Some(tok) = val.get("access_token").and_then(|v| v.as_str()) {
            let now_secs = now_unix_secs();
            return Ok(StoredOAuthToken {
                access_token: tok.to_string(),
                refresh_token: val
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                expires_at_secs: val
                    .get("expires_in")
                    .and_then(|v| v.as_u64())
                    .map(|d| now_secs + d),
                token_type: val
                    .get("token_type")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                session_token: None,
                session_expires_at_secs: None,
            });
        }
        match val.get("error").and_then(|v| v.as_str()) {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval += std::time::Duration::from_secs(5);
                continue;
            }
            Some(other) => anyhow::bail!("device flow error: {other}"),
            None => anyhow::bail!("unexpected device token response: {val}"),
        }
    }
}

/// Exchanges a GitHub OAuth token for a short-lived GitHub Copilot bearer token.
pub async fn exchange_github_copilot_session(github_token: &str) -> Result<(String, u64)> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Emu/0.2.4")
        .build()?;
    let resp = client
        .get("https://api.github.com/copilot_internal/v2/token")
        .header("Authorization", format!("token {github_token}"))
        .header("Editor-Version", "TermEmu/0.2.4")
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("GitHub Copilot token exchange HTTP {}", resp.status());
    }
    let val: serde_json::Value = resp.json().await?;
    let tok = val
        .get("token")
        .and_then(|v| v.as_str())
        .context("missing copilot token")?
        .to_string();
    let exp = val
        .get("expires_at")
        .and_then(|v| v.as_u64())
        .unwrap_or_else(|| now_unix_secs() + 1500);
    Ok((tok, exp))
}

pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
