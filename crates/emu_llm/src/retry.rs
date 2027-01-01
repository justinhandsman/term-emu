//! Retry policy, exponential jittered backoff, and `LlmProvider` trait for mockable testing.

use crate::auth::AuthManager;
use crate::catalog::{ModelCatalog, ModelSpec, ProviderSpec};
use crate::types::{LlmError, LlmErrorKind, LlmRequest, StreamEvent, TokenUsage};
use crate::wire::{EventStream, dispatch_stream};
use async_trait::async_trait;
use futures::StreamExt;
use parking_lot::RwLock;
use rand::Rng;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct RetryConfig {
    pub max_attempts: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay_ms: 600,
            max_delay_ms: 15_000,
        }
    }
}

impl RetryConfig {
    pub fn delay_ms(&self, attempt: u32, retry_after_ms: Option<u64>) -> u64 {
        if let Some(ra) = retry_after_ms {
            return ra.clamp(200, self.max_delay_ms);
        }
        let exp = self
            .base_delay_ms
            .saturating_mul(1u64 << attempt.saturating_sub(1).min(6));
        let capped = exp.min(self.max_delay_ms);
        let jitter: u64 = rand::rng().random_range(0..=(capped / 4).max(1));
        capped.saturating_add(jitter)
    }
}

#[derive(Debug, Clone)]
pub struct RetryStatusEvent {
    pub attempt: u32,
    pub max_attempts: u32,
    pub delay_ms: u64,
    pub error_message: String,
    pub finished: bool,
    pub success: bool,
}

pub type RetryCallback = Arc<dyn Fn(RetryStatusEvent) + Send + Sync>;

/// Abstract LLM execution backend (real multi-provider `LlmClient` OR scripted mock for tests).
#[async_trait]
pub trait LlmBackend: Send + Sync {
    async fn stream(
        &self,
        req: LlmRequest,
        on_retry: Option<RetryCallback>,
    ) -> Result<(ProviderSpec, ModelSpec, EventStream), LlmError>;

    fn resolve_model(&self, spec: &str) -> Option<(ProviderSpec, ModelSpec)>;
}

/// Primary multi-provider LLM client combining `ModelCatalog`, `AuthManager`, HTTP/2 pool, and retries.
pub struct LlmClient {
    http: reqwest::Client,
    pub catalog: Arc<RwLock<ModelCatalog>>,
    pub auth: Arc<AuthManager>,
    pub retry: RetryConfig,
}

impl LlmClient {
    pub fn new(catalog: ModelCatalog, auth: AuthManager) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .pool_idle_timeout(Duration::from_secs(90))
            .user_agent(concat!("emu/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest rustls client");
        Self {
            http,
            catalog: Arc::new(RwLock::new(catalog)),
            auth: Arc::new(auth),
            retry: RetryConfig::default(),
        }
    }

    pub fn load_default() -> anyhow::Result<Self> {
        let catalog = ModelCatalog::load_default()?;
        let auth = AuthManager::load_default();
        Ok(Self::new(catalog, auth))
    }

    /// Convenience helper for single-shot non-streaming text completions (e.g., AI commit messages, compaction).
    pub async fn complete_text(&self, req: LlmRequest) -> Result<(String, TokenUsage, f64), LlmError> {
        let (_, model, mut stream) = self.stream(req, None).await?;
        let mut text = String::new();
        let mut usage = TokenUsage::default();
        while let Some(ev) = stream.next().await {
            match ev? {
                StreamEvent::TextDelta(t) => text.push_str(&t),
                StreamEvent::Usage(u) => usage.merge(&u),
                StreamEvent::Done(_) => break,
                _ => {}
            }
        }
        let cost = model.cost.estimate_usd(&usage);
        Ok((text, usage, cost))
    }
}

#[async_trait]
impl LlmBackend for LlmClient {
    fn resolve_model(&self, spec: &str) -> Option<(ProviderSpec, ModelSpec)> {
        self.catalog.read().resolve(spec)
    }

    async fn stream(
        &self,
        req: LlmRequest,
        on_retry: Option<RetryCallback>,
    ) -> Result<(ProviderSpec, ModelSpec, EventStream), LlmError> {
        let spec_str = format!("{}/{}", req.provider_id, req.model_id);
        let (provider, model) = self
            .catalog
            .read()
            .resolve(&spec_str)
            .or_else(|| self.catalog.read().resolve(&req.model_id))
            .ok_or_else(|| {
                LlmError::new(
                    LlmErrorKind::InvalidRequest,
                    format!("Unknown provider/model: `{spec_str}`"),
                )
            })?;

        let mut attempt = 0u32;
        let mut refreshed_auth_once = false;

        loop {
            attempt += 1;
            let auth = self.auth.resolve_for_provider(&provider).await?;
            match dispatch_stream(&self.http, &provider, &model, &req, &auth).await {
                Ok(stream) => {
                    if attempt > 1
                        && let Some(ref cb) = on_retry
                    {
                        cb(RetryStatusEvent {
                            attempt,
                            max_attempts: self.retry.max_attempts,
                            delay_ms: 0,
                            error_message: String::new(),
                            finished: true,
                            success: true,
                        });
                    }
                    return Ok((provider, model, stream));
                }
                Err(err) => {
                    if err.kind == LlmErrorKind::AuthExpired && !refreshed_auth_once {
                        refreshed_auth_once = true;
                        self.auth.reload_vault_cache();
                        continue;
                    }
                    if !err.is_retryable() || attempt >= self.retry.max_attempts {
                        if attempt > 1
                            && let Some(ref cb) = on_retry
                        {
                            cb(RetryStatusEvent {
                                attempt,
                                max_attempts: self.retry.max_attempts,
                                delay_ms: 0,
                                error_message: err.message.clone(),
                                finished: true,
                                success: false,
                            });
                        }
                        return Err(err);
                    }
                    let delay_ms = self.retry.delay_ms(attempt, err.retry_after_ms);
                    if let Some(ref cb) = on_retry {
                        cb(RetryStatusEvent {
                            attempt,
                            max_attempts: self.retry.max_attempts,
                            delay_ms,
                            error_message: err.message.clone(),
                            finished: false,
                            success: false,
                        });
                    }
                    tokio::select! {
                        _ = req.cancel.cancelled() => {
                            return Err(LlmError::new(LlmErrorKind::Cancelled, "request cancelled during retry backoff"));
                        }
                        _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                    }
                }
            }
        }
    }
}
