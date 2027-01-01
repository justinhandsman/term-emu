//! Canonical wire adapter registry dispatching across all 6 `WireFamily` implementations.

pub mod anthropic;
pub mod azure;
pub mod bedrock_converse;
pub mod google_gemini;
pub mod openai_chat;
pub mod openai_responses;

use crate::auth::ResolvedAuth;
use crate::catalog::{ModelCatalog, ModelSpec, ProviderSpec};
use crate::types::{LlmError, LlmRequest, StreamEvent, WireFamily};
use futures::Stream;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::sync::mpsc;

pub type EventStream = Pin<Box<dyn Stream<Item = Result<StreamEvent, LlmError>> + Send>>;

pub(crate) struct ChannelStream<T> {
    rx: mpsc::Receiver<T>,
}

impl<T> ChannelStream<T> {
    pub(crate) fn new(rx: mpsc::Receiver<T>) -> Self {
        Self { rx }
    }
}

impl<T> Stream for ChannelStream<T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

pub async fn dispatch_stream(
    client: &reqwest::Client,
    provider: &ProviderSpec,
    model: &ModelSpec,
    req: &LlmRequest,
    auth: &ResolvedAuth,
) -> Result<EventStream, LlmError> {
    match ModelCatalog::effective_wire_family(provider, model) {
        WireFamily::AnthropicMessages => {
            anthropic::stream_anthropic(client, provider, model, req, auth).await
        }
        WireFamily::OpenAiResponses => {
            openai_responses::stream_openai_responses(client, provider, model, req, auth, None)
                .await
        }
        WireFamily::OpenAiChatCompletions => {
            openai_chat::stream_openai_chat(client, provider, model, req, auth, None).await
        }
        WireFamily::GoogleGemini => {
            google_gemini::stream_google_gemini(client, provider, model, req, auth).await
        }
        WireFamily::AwsBedrockConverse => {
            bedrock_converse::stream_bedrock_converse(client, provider, model, req, auth).await
        }
        WireFamily::AzureOpenAi => {
            azure::stream_azure_openai(client, provider, model, req, auth).await
        }
    }
}

pub fn parse_retry_after_ms(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let raw = headers.get("retry-after")?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs.saturating_mul(1000));
    }
    None
}
