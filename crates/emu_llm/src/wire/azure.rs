//! Azure OpenAI & Azure AI Foundry wire adapter.
//!
//! Routes deployment-scoped URLs and API-key / Entra ID headers cleanly onto either
//! `OpenAiResponses` (GPT-5/o3/o4) or `OpenAiChatCompletions`.

use crate::auth::ResolvedAuth;
use crate::catalog::{ModelSpec, ProviderSpec};
use crate::types::{LlmError, LlmErrorKind, LlmRequest};
use crate::wire::EventStream;
use crate::wire::openai_chat::stream_openai_chat;
use crate::wire::openai_responses::stream_openai_responses;

pub async fn stream_azure_openai(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
) -> Result<EventStream, LlmError> {
    let cfg = match auth {
        ResolvedAuth::Azure(c) => c,
        _ => {
            return Err(LlmError::new(
                LlmErrorKind::AuthMissing,
                "Azure adapter requires AZURE_OPENAI_ENDPOINT + key or Entra ID",
            ));
        }
    };

    let use_responses = model.supports_reasoning
        || req.model_id.contains("gpt-5")
        || req.model_id.starts_with("o3")
        || req.model_id.starts_with("o4");

    if use_responses {
        let url = format!(
            "{}/openai/v1/responses?api-version={}",
            cfg.endpoint, cfg.api_version
        );
        stream_openai_responses(client, provider, model, req, auth, Some(url)).await
    } else {
        let url = format!(
            "{}/openai/deployments/{}/chat/completions?api-version={}",
            cfg.endpoint, req.model_id, cfg.api_version
        );
        stream_openai_chat(client, provider, model, req, auth, Some(url)).await
    }
}
