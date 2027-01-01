//! Zero-config local inference server auto-discovery (Ollama, LM Studio, llama.cpp, vLLM, MLX-LM).

use crate::catalog::ModelCatalog;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct LocalEndpointProbe {
    pub provider_id: &'static str,
    pub base_url: &'static str,
    pub probe_url: &'static str,
    pub is_ollama: bool,
}

pub const DEFAULT_LOCAL_PROBES: &[LocalEndpointProbe] = &[
    LocalEndpointProbe {
        provider_id: "ollama",
        base_url: "http://127.0.0.1:11434/v1",
        probe_url: "http://127.0.0.1:11434/api/tags",
        is_ollama: true,
    },
    LocalEndpointProbe {
        provider_id: "lmstudio",
        base_url: "http://127.0.0.1:1234/v1",
        probe_url: "http://127.0.0.1:1234/v1/models",
        is_ollama: false,
    },
    LocalEndpointProbe {
        provider_id: "llamacpp",
        base_url: "http://127.0.0.1:8080/v1",
        probe_url: "http://127.0.0.1:8080/v1/models",
        is_ollama: false,
    },
    LocalEndpointProbe {
        provider_id: "vllm",
        base_url: "http://127.0.0.1:8000/v1",
        probe_url: "http://127.0.0.1:8000/v1/models",
        is_ollama: false,
    },
];

#[derive(Debug, Clone)]
pub struct DiscoveredLocalProvider {
    pub provider_id: String,
    pub base_url: String,
    pub models: Vec<String>,
}

/// Probes all standard localhost inference servers in parallel with a tight 250ms timeout.
pub async fn discover_local_servers(probes: &[LocalEndpointProbe]) -> Vec<DiscoveredLocalProvider> {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_millis(250))
        .timeout(Duration::from_millis(600))
        .build()
    else {
        return Vec::new();
    };

    let futs = probes.iter().map(|probe| {
        let client = client.clone();
        let pid = probe.provider_id.to_string();
        let base_url = probe.base_url.to_string();
        let probe_url = probe.probe_url.to_string();
        let is_ollama = probe.is_ollama;
        async move {
            let resp = client.get(&probe_url).send().await.ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body: Value = resp.json().await.ok()?;
            let models = parse_discovered_models(&body, is_ollama);
            if models.is_empty() {
                return None;
            }
            Some(DiscoveredLocalProvider {
                provider_id: pid,
                base_url,
                models,
            })
        }
    });

    futures::future::join_all(futs)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// Probes default localhost ports and registers any live models into `catalog`.
pub async fn populate_catalog_with_local_models(catalog: &mut ModelCatalog) -> usize {
    let found = discover_local_servers(DEFAULT_LOCAL_PROBES).await;
    let mut total = 0usize;
    for entry in found {
        total += entry.models.len();
        catalog.register_local_models(&entry.provider_id, &entry.base_url, entry.models);
    }
    total
}

pub fn parse_discovered_models(body: &Value, is_ollama: bool) -> Vec<String> {
    if is_ollama {
        return body
            .get("models")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
    }
    body.get("data")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(|n| n.as_str()).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}
