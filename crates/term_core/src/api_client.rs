//! Pure GPUI-free core domain, persistence, cURL codec, environment variable
//! interpolation, and native cancellable HTTP execution engine for the
//! Arc-inspired API Client pane.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Default request timeout in milliseconds (30 seconds).
pub const DEFAULT_API_TIMEOUT_MS: u64 = 30_000;

/// Maximum number of history entries retained in [`ApiWorkspaceStore`].
pub const MAX_API_HISTORY_ENTRIES: usize = 100;

/// Maximum size in bytes accepted when loading `.term-emu/api-client.json` (8 MiB).
pub const MAX_API_STORE_BYTES: u64 = 8 * 1024 * 1024;

/// Maximum response body bytes captured from `curl` stdout (16 MiB).
pub const MAX_API_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

const CURL_META_SENTINEL: &str = "\n__TERM_EMU_CURL_META__";
const CURL_META_PREFIX: &str = "__TERM_EMU_CURL_META__";
const CURL_WRITE_OUT_FORMAT: &str = "%{stderr}\n__TERM_EMU_CURL_META__%{http_code}\t%{time_namelookup}\t%{time_connect}\t%{time_appconnect}\t%{time_starttransfer}\t%{time_total}\t%{size_download}\t%{num_redirects}\t%{url_effective}";

// ============================================================================
// Domain Types
// ============================================================================

/// Supported HTTP verbs for API requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl HttpMethod {
    pub const ALL: &'static [HttpMethod] = &[
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Head,
        Self::Options,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "PATCH" => Self::Patch,
            "DELETE" => Self::Delete,
            "HEAD" => Self::Head,
            "OPTIONS" => Self::Options,
            _ => Self::Get,
        }
    }

    pub fn typically_has_body(self) -> bool {
        matches!(self, Self::Post | Self::Put | Self::Patch)
    }
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Editable key/value row used for query params, headers, form fields, and env variables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyValueRow {
    pub id: String,
    pub enabled: bool,
    pub key: String,
    pub value: String,
    pub description: String,
}

impl Default for KeyValueRow {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            enabled: true,
            key: String::new(),
            value: String::new(),
            description: String::new(),
        }
    }
}

impl KeyValueRow {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            enabled: true,
            key: key.into(),
            value: value.into(),
            description: String::new(),
        }
    }

    pub fn with_description(
        key: impl Into<String>,
        value: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            enabled: true,
            key: key.into(),
            value: value.into(),
            description: description.into(),
        }
    }
}

/// Where an API Key credential is attached on outgoing requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

impl ApiKeyLocation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Header => "Header",
            Self::Query => "Query Param",
        }
    }
}

/// Authentication configuration for an [`ApiRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApiAuth {
    #[default]
    None,
    Bearer {
        #[serde(default)]
        token: String,
    },
    Basic {
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
    },
    ApiKey {
        #[serde(default)]
        key: String,
        #[serde(default)]
        value: String,
        #[serde(default)]
        location: ApiKeyLocation,
    },
}

impl ApiAuth {
    pub fn label(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Bearer { .. } => "Bearer Token",
            Self::Basic { .. } => "Basic Auth",
            Self::ApiKey { .. } => "API Key",
        }
    }
}

/// Request body payload mode for an [`ApiRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApiBody {
    #[default]
    None,
    Json {
        #[serde(default)]
        content: String,
    },
    GraphQL {
        #[serde(default)]
        query: String,
        #[serde(default)]
        variables: String,
    },
    FormUrlEncoded {
        #[serde(default)]
        rows: Vec<KeyValueRow>,
    },
    Raw {
        #[serde(default)]
        content: String,
        #[serde(default)]
        content_type: String,
    },
}

impl ApiBody {
    pub fn label(&self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Json { .. } => "JSON",
            Self::GraphQL { .. } => "GraphQL",
            Self::FormUrlEncoded { .. } => "Form URL-Encoded",
            Self::Raw { .. } => "Raw",
        }
    }

    pub fn default_content_type(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Json { .. } | Self::GraphQL { .. } => Some("application/json"),
            Self::FormUrlEncoded { .. } => Some("application/x-www-form-urlencoded"),
            Self::Raw { content_type, .. } => {
                let trimmed = content_type.trim();
                if trimmed.is_empty() {
                    Some("text/plain")
                } else {
                    Some(trimmed)
                }
            }
        }
    }
}

fn default_timeout_ms() -> u64 {
    DEFAULT_API_TIMEOUT_MS
}

fn default_follow_redirects() -> bool {
    true
}

/// Complete saved HTTP/GraphQL request definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiRequest {
    pub id: String,
    pub name: String,
    pub collection_id: Option<String>,
    pub method: HttpMethod,
    pub url: String,
    pub params: Vec<KeyValueRow>,
    pub headers: Vec<KeyValueRow>,
    pub auth: ApiAuth,
    pub body: ApiBody,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default = "default_follow_redirects")]
    pub follow_redirects: bool,
}

impl Default for ApiRequest {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "New Request".to_string(),
            collection_id: None,
            method: HttpMethod::Get,
            url: String::new(),
            params: Vec::new(),
            headers: Vec::new(),
            auth: ApiAuth::None,
            body: ApiBody::None,
            timeout_ms: DEFAULT_API_TIMEOUT_MS,
            follow_redirects: true,
        }
    }
}

impl ApiRequest {
    pub fn new(
        name: impl Into<String>,
        method: HttpMethod,
        url: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            method,
            url: url.into(),
            ..Self::default()
        }
    }
}

/// Logical folder grouping saved API requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiCollection {
    pub id: String,
    pub name: String,
    pub description: String,
}

impl Default for ApiCollection {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "Untitled Collection".to_string(),
            description: String::new(),
        }
    }
}

impl ApiCollection {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            description: description.into(),
        }
    }
}

/// Named environment holding `{{variable}}` substitutions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiEnvironment {
    pub id: String,
    pub name: String,
    pub variables: Vec<KeyValueRow>,
}

impl Default for ApiEnvironment {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: "Environment".to_string(),
            variables: Vec::new(),
        }
    }
}

impl ApiEnvironment {
    pub fn new(name: impl Into<String>, variables: Vec<KeyValueRow>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            variables,
        }
    }
}

/// Granular HTTP timing breakdown in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ApiTimings {
    pub dns_ms: f64,
    pub connect_ms: f64,
    pub tls_ms: f64,
    pub ttfb_ms: f64,
    pub total_ms: f64,
}

/// Result returned by [`execute_api_request`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ApiResponse {
    pub status_code: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub pretty_body: Option<String>,
    pub content_type: String,
    pub size_bytes: usize,
    pub timings: ApiTimings,
    pub redirect_count: u32,
    pub effective_url: String,
    pub truncated: bool,
    pub error: Option<String>,
}

impl ApiResponse {
    pub fn error_response(
        message: impl Into<String>,
        effective_url: impl Into<String>,
        elapsed_ms: f64,
    ) -> Self {
        Self {
            effective_url: effective_url.into(),
            timings: ApiTimings {
                total_ms: elapsed_ms.max(0.0),
                ..ApiTimings::default()
            },
            error: Some(message.into()),
            ..Self::default()
        }
    }
}

/// Snapshot of a previously executed request stored newest-first in history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiHistoryEntry {
    pub id: String,
    pub timestamp_ms: u64,
    pub method: HttpMethod,
    pub url: String,
    pub status_code: u16,
    pub elapsed_ms: u64,
    pub size_bytes: usize,
    pub request: ApiRequest,
}

impl Default for ApiHistoryEntry {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            timestamp_ms: now_unix_ms(),
            method: HttpMethod::Get,
            url: String::new(),
            status_code: 0,
            elapsed_ms: 0,
            size_bytes: 0,
            request: ApiRequest::default(),
        }
    }
}

impl ApiHistoryEntry {
    pub fn from_execution(request: &ApiRequest, response: &ApiResponse) -> Self {
        let url = if response.effective_url.trim().is_empty() {
            request.url.clone()
        } else {
            response.effective_url.clone()
        };
        Self {
            id: Uuid::new_v4().to_string(),
            timestamp_ms: now_unix_ms(),
            method: request.method,
            url,
            status_code: response.status_code,
            elapsed_ms: response.timings.total_ms.round().max(0.0) as u64,
            size_bytes: response.size_bytes,
            request: request.clone(),
        }
    }
}

/// Workspace-scoped store persisted to `<root_dir>/.term-emu/api-client.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ApiWorkspaceStore {
    pub collections: Vec<ApiCollection>,
    pub requests: Vec<ApiRequest>,
    pub environments: Vec<ApiEnvironment>,
    pub active_environment_id: Option<String>,
    pub active_request_id: Option<String>,
    pub history: Vec<ApiHistoryEntry>,
}

impl ApiWorkspaceStore {
    /// Creates an immediately usable starter workspace with example requests and a Local environment.
    pub fn seeded_default() -> Self {
        let starter_collection = ApiCollection::new(
            "Starter API",
            "Ready-to-run HTTP & JSON examples to explore the API Client",
        );
        let collection_id = starter_collection.id.clone();

        let mut get_req = ApiRequest::new(
            "Inspect GET Request",
            HttpMethod::Get,
            "https://httpbin.org/get",
        );
        get_req.collection_id = Some(collection_id.clone());
        get_req.params = vec![KeyValueRow::with_description(
            "client",
            "term-emu",
            "Identifies this API Client pane",
        )];
        get_req.headers = vec![KeyValueRow::new("Accept", "application/json")];

        let mut post_req = ApiRequest::new(
            "Create JSON Payload",
            HttpMethod::Post,
            "https://httpbin.org/post",
        );
        post_req.collection_id = Some(collection_id.clone());
        post_req.headers = vec![
            KeyValueRow::new("Accept", "application/json"),
            KeyValueRow::new("Content-Type", "application/json"),
        ];
        post_req.body = ApiBody::Json {
            content: "{\n  \"service\": \"term-emu\",\n  \"feature\": \"api-client\",\n  \"ready\": true\n}"
                .to_string(),
        };

        let mut local_health_req = ApiRequest::new(
            "Local Health Check",
            HttpMethod::Get,
            "{{base_url}}/status/200",
        );
        local_health_req.collection_id = Some(collection_id);
        local_health_req.headers = vec![KeyValueRow::new("Accept", "application/json")];

        let local_env = ApiEnvironment::new(
            "Local",
            vec![
                KeyValueRow::with_description(
                    "base_url",
                    "http://localhost:3000",
                    "Local development server base URL",
                ),
                KeyValueRow::with_description(
                    "api_token",
                    "",
                    "Optional Bearer token for authenticated endpoints",
                ),
            ],
        );

        let active_environment_id = Some(local_env.id.clone());
        let active_request_id = Some(get_req.id.clone());

        Self {
            collections: vec![starter_collection],
            requests: vec![get_req, post_req, local_health_req],
            environments: vec![local_env],
            active_environment_id,
            active_request_id,
            history: Vec::new(),
        }
    }

    pub fn active_environment(&self) -> Option<&ApiEnvironment> {
        let id = self.active_environment_id.as_deref()?;
        self.environments.iter().find(|env| env.id == id)
    }

    pub fn active_request(&self) -> Option<&ApiRequest> {
        self.active_request_id
            .as_deref()
            .and_then(|id| self.requests.iter().find(|req| req.id == id))
            .or_else(|| self.requests.first())
    }

    pub fn active_request_mut(&mut self) -> Option<&mut ApiRequest> {
        if let Some(id) = self.active_request_id.clone()
            && let Some(pos) = self.requests.iter().position(|req| req.id == id)
        {
            return self.requests.get_mut(pos);
        }
        self.requests.first_mut()
    }

    /// Prepends an execution record to history, enforcing [`MAX_API_HISTORY_ENTRIES`].
    pub fn push_history(&mut self, entry: ApiHistoryEntry) {
        self.history.insert(0, entry);
        if self.history.len() > MAX_API_HISTORY_ENTRIES {
            self.history.truncate(MAX_API_HISTORY_ENTRIES);
        }
    }

    /// Reconciles active pointers and enforces history bounds after loading from disk.
    pub fn sanitize(&mut self) {
        if self.history.len() > MAX_API_HISTORY_ENTRIES {
            self.history.truncate(MAX_API_HISTORY_ENTRIES);
        }
        if self
            .active_request_id
            .as_deref()
            .is_none_or(|id| !self.requests.iter().any(|r| r.id == id))
        {
            self.active_request_id = self.requests.first().map(|r| r.id.clone());
        }
        if let Some(env_id) = self.active_environment_id.as_deref()
            && !self.environments.iter().any(|e| e.id == env_id)
        {
            self.active_environment_id = None;
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ============================================================================
// Pure Helpers: Interpolation, URLs, Base64, JSON, Formatting
// ============================================================================

/// Replaces `{{var_name}}` placeholders using enabled variables from `env`.
///
/// Whitespace inside braces (e.g. `{{ base_url }}`) is trimmed. Unresolved
/// placeholders and malformed `{{` sequences are left intact.
pub fn interpolate_template(input: &str, env: Option<&ApiEnvironment>) -> String {
    if !input.contains("{{") {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(open_idx) = rest.find("{{") {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 2..];
        let Some(close_idx) = after_open.find("}}") else {
            out.push_str(&rest[open_idx..]);
            return out;
        };

        let raw_inner = &after_open[..close_idx];
        let var_name = raw_inner.trim();
        let resolved = if !var_name.is_empty() {
            env.and_then(|e| {
                e.variables
                    .iter()
                    .find(|row| row.enabled && row.key.trim() == var_name)
                    .map(|row| row.value.as_str())
            })
        } else {
            None
        };

        if let Some(val) = resolved {
            out.push_str(val);
        } else {
            out.push_str("{{");
            out.push_str(raw_inner);
            out.push_str("}}");
        }

        rest = &after_open[close_idx + 2..];
    }

    out.push_str(rest);
    out
}

/// Extracts unique `{{var_name}}` variable names referenced in `input` in order of appearance.
pub fn find_template_vars(input: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = input;

    while let Some(open_idx) = rest.find("{{") {
        let after_open = &rest[open_idx + 2..];
        let Some(close_idx) = after_open.find("}}") else {
            break;
        };
        let var_name = after_open[..close_idx].trim();
        if !var_name.is_empty() && seen.insert(var_name.to_string()) {
            found.push(var_name.to_string());
        }
        rest = &after_open[close_idx + 2..];
    }

    found
}

/// Percent-encodes a single URI query/form component according to RFC 3986 unreserved rules.
pub fn url_encode_component(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for &byte in s.as_bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// Decodes a percent-encoded (and `+`-as-space) URI query/form component.
pub fn url_decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Builds the final interpolated URL including enabled query parameters and query-based API keys.
pub fn build_effective_url(
    base_url: &str,
    params: &[KeyValueRow],
    auth: &ApiAuth,
    env: Option<&ApiEnvironment>,
) -> String {
    let interpolated_base = interpolate_template(base_url.trim(), env);
    let (without_frag, fragment) = match interpolated_base.split_once('#') {
        Some((before, frag)) => (before, Some(frag)),
        None => (interpolated_base.as_str(), None),
    };

    let mut query_pairs: Vec<(String, String)> = Vec::new();
    for row in params {
        if !row.enabled {
            continue;
        }
        let key = interpolate_template(row.key.trim(), env);
        if key.is_empty() {
            continue;
        }
        let value = interpolate_template(&row.value, env);
        query_pairs.push((key, value));
    }

    if let ApiAuth::ApiKey {
        key,
        value,
        location: ApiKeyLocation::Query,
    } = auth
    {
        let resolved_key = interpolate_template(key.trim(), env);
        if !resolved_key.is_empty() {
            let resolved_value = interpolate_template(value, env);
            query_pairs.push((resolved_key, resolved_value));
        }
    }

    let mut result = without_frag.to_string();
    if !query_pairs.is_empty() {
        let encoded = query_pairs
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode_component(k), url_encode_component(v)))
            .collect::<Vec<_>>()
            .join("&");

        if result.contains('?') {
            if !result.ends_with('?') && !result.ends_with('&') {
                result.push('&');
            }
            result.push_str(&encoded);
        } else {
            result.push('?');
            result.push_str(&encoded);
        }
    }

    if let Some(frag) = fragment {
        result.push('#');
        result.push_str(frag);
    }

    result
}

/// Splits a URL into `(base_url_without_query, parsed_query_rows)`.
pub fn parse_query_params_from_url(url: &str) -> (String, Vec<KeyValueRow>) {
    let (without_frag, fragment) = match url.split_once('#') {
        Some((before, frag)) => (before, Some(frag)),
        None => (url, None),
    };

    let Some((base, query)) = without_frag.split_once('?') else {
        return (url.to_string(), Vec::new());
    };

    let mut rows = Vec::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_k, raw_v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let key = url_decode_component(raw_k);
        if key.is_empty() {
            continue;
        }
        let value = url_decode_component(raw_v);
        rows.push(KeyValueRow::new(key, value));
    }

    let mut clean_base = base.to_string();
    if let Some(frag) = fragment {
        clean_base.push('#');
        clean_base.push_str(frag);
    }

    (clean_base, rows)
}

/// Encodes arbitrary bytes using RFC 4648 standard Base64 with `=` padding.
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    if bytes.is_empty() {
        return String::new();
    }

    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        let n = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if cleaned.is_empty() {
        return Some(Vec::new());
    }
    if !cleaned.len().is_multiple_of(4) {
        return None;
    }

    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let mut out = Vec::with_capacity((cleaned.len() / 4) * 3);
    for chunk in cleaned.as_chunks::<4>().0 {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c_pad = chunk[2] == b'=';
        let d_pad = chunk[3] == b'=';
        if c_pad && !d_pad {
            return None;
        }
        let c = if c_pad { 0 } else { val(chunk[2])? };
        let d = if d_pad { 0 } else { val(chunk[3])? };

        let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
        out.push(((n >> 16) & 0xFF) as u8);
        if !c_pad {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !d_pad {
            out.push((n & 0xFF) as u8);
        }
    }
    Some(out)
}

/// Pretty-prints valid JSON with 2-space indentation.
pub fn prettify_json(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("JSON input is empty".to_string());
    }
    let parsed: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|err| format!("Invalid JSON: {err}"))?;
    serde_json::to_string_pretty(&parsed).map_err(|err| format!("Failed to format JSON: {err}"))
}

/// Minifies valid JSON to compact single-line representation.
pub fn minify_json(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("JSON input is empty".to_string());
    }
    let parsed: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|err| format!("Invalid JSON: {err}"))?;
    serde_json::to_string(&parsed).map_err(|err| format!("Failed to minify JSON: {err}"))
}

/// Validates and normalizes an API URL for safe HTTP/HTTPS execution.
///
/// - Allows `http://` and `https://`.
/// - Auto-prepends `http://` for bare `localhost` / `127.0.0.1` / `0.0.0.0` / `[::1]` hosts.
/// - Auto-prepends `https://` for other bare hostnames (e.g. `api.example.com/v1`).
/// - Rejects dangerous schemes (`file://`, `ftp://`, `gopher://`, `javascript:`, etc.)
///   and any control characters (`\r`, `\n`, `\0`, etc.).
pub fn validate_api_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Request URL cannot be empty".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Request URL contains disallowed control characters".to_string());
    }
    if trimmed.starts_with('-') {
        return Err("Request URL cannot start with '-'".to_string());
    }

    let normalized = if let Some((scheme, rest)) = trimmed.split_once("://") {
        let lower_scheme = scheme.to_ascii_lowercase();
        if lower_scheme != "http" && lower_scheme != "https" {
            return Err(format!(
                "Unsupported URL scheme '{scheme}://': only http:// and https:// are allowed"
            ));
        }
        if rest.is_empty() || rest.starts_with('/') {
            return Err("Request URL is missing a host".to_string());
        }
        format!("{lower_scheme}://{rest}")
    } else {
        // Distinguish colon schemes like `file:/etc/passwd` or `javascript:alert(1)` from `host:port`.
        let authority_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
        let authority = &trimmed[..authority_end];
        if !authority.starts_with('[')
            && let Some((left, right)) = authority.split_once(':')
        {
            let is_valid_port = !right.is_empty()
                && right.len() <= 5
                && right.bytes().all(|b| b.is_ascii_digit())
                && right.parse::<u16>().is_ok();
            if !is_valid_port {
                return Err(format!(
                    "Unsupported URL scheme '{left}:': only http:// and https:// are allowed"
                ));
            }
        }

        if is_local_bare_host(authority) {
            format!("http://{trimmed}")
        } else {
            format!("https://{trimmed}")
        }
    };

    let after_scheme = normalized
        .strip_prefix("https://")
        .or_else(|| normalized.strip_prefix("http://"))
        .unwrap_or("");
    let host_part = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    if host_part.is_empty() || host_part.starts_with(':') {
        return Err("Request URL is missing a valid host".to_string());
    }
    if host_part.chars().any(char::is_whitespace) {
        return Err("Request URL host cannot contain whitespace".to_string());
    }

    Ok(normalized)
}

fn is_local_bare_host(authority: &str) -> bool {
    let lower = authority.to_ascii_lowercase();
    lower == "localhost"
        || lower.starts_with("localhost:")
        || lower == "127.0.0.1"
        || lower.starts_with("127.0.0.1:")
        || lower == "0.0.0.0"
        || lower.starts_with("0.0.0.0:")
        || lower == "[::1]"
        || lower.starts_with("[::1]:")
}

/// Formats a byte count into a human-readable compact size string.
pub fn format_byte_size(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.2} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Standard HTTP status reason phrase for common status codes.
pub fn http_status_reason(code: u16) -> &'static str {
    match code {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        418 => "I'm a teapot",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

// ============================================================================
// cURL Codec (Export & Import)
// ============================================================================

fn shell_single_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn sanitize_header_part(value: &str) -> String {
    value
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '\0')
        .collect()
}

fn build_body_payload(
    body: &ApiBody,
    env: Option<&ApiEnvironment>,
) -> Result<(Option<String>, Option<String>), String> {
    match body {
        ApiBody::None => Ok((None, None)),
        ApiBody::Json { content } => {
            let resolved = interpolate_template(content, env);
            Ok((Some(resolved), Some("application/json".to_string())))
        }
        ApiBody::GraphQL { query, variables } => {
            let resolved_query = interpolate_template(query, env);
            let resolved_vars_raw = interpolate_template(variables, env);
            let vars_trimmed = resolved_vars_raw.trim();
            let vars_value = if vars_trimmed.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str::<serde_json::Value>(vars_trimmed)
                    .map_err(|err| format!("Invalid GraphQL variables JSON: {err}"))?
            };
            let payload = serde_json::json!({
                "query": resolved_query,
                "variables": vars_value,
            });
            let serialized = serde_json::to_string(&payload)
                .map_err(|err| format!("Failed to serialize GraphQL body: {err}"))?;
            Ok((Some(serialized), Some("application/json".to_string())))
        }
        ApiBody::FormUrlEncoded { rows } => {
            let encoded = rows
                .iter()
                .filter(|row| row.enabled)
                .filter_map(|row| {
                    let k = interpolate_template(row.key.trim(), env);
                    if k.is_empty() {
                        return None;
                    }
                    let v = interpolate_template(&row.value, env);
                    Some(format!(
                        "{}={}",
                        url_encode_component(&k),
                        url_encode_component(&v)
                    ))
                })
                .collect::<Vec<_>>()
                .join("&");
            Ok((
                Some(encoded),
                Some("application/x-www-form-urlencoded".to_string()),
            ))
        }
        ApiBody::Raw {
            content,
            content_type,
        } => {
            let resolved = interpolate_template(content, env);
            let ct = interpolate_template(content_type.trim(), env);
            let default_ct = if ct.is_empty() {
                Some("text/plain".to_string())
            } else {
                Some(ct)
            };
            Ok((Some(resolved), default_ct))
        }
    }
}

/// Exports an [`ApiRequest`] as a clean POSIX single-quoted multiline `curl` command.
pub fn export_to_curl(req: &ApiRequest, env: Option<&ApiEnvironment>) -> String {
    let effective_url = build_effective_url(&req.url, &req.params, &req.auth, env);
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!(
        "curl -X {} {}",
        req.method.as_str(),
        shell_single_quote(&effective_url)
    ));

    let mut has_auth_header = false;
    let mut has_content_type = false;

    for row in &req.headers {
        if !row.enabled {
            continue;
        }
        let k = sanitize_header_part(interpolate_template(row.key.trim(), env).trim());
        if k.is_empty() {
            continue;
        }
        let v = sanitize_header_part(&interpolate_template(&row.value, env));
        if k.eq_ignore_ascii_case("authorization") {
            has_auth_header = true;
        }
        if k.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        parts.push(format!("-H {}", shell_single_quote(&format!("{k}: {v}"))));
    }

    match &req.auth {
        ApiAuth::None => {}
        ApiAuth::Bearer { token } => {
            if !has_auth_header {
                let resolved = sanitize_header_part(&interpolate_template(token, env));
                if !resolved.is_empty() {
                    parts.push(format!(
                        "-H {}",
                        shell_single_quote(&format!("Authorization: Bearer {resolved}"))
                    ));
                }
            }
        }
        ApiAuth::Basic { username, password } => {
            if !has_auth_header {
                let user = interpolate_template(username, env);
                let pass = interpolate_template(password, env);
                parts.push(format!("-u {}", shell_single_quote(&format!("{user}:{pass}"))));
            }
        }
        ApiAuth::ApiKey {
            key,
            value,
            location: ApiKeyLocation::Header,
        } => {
            let k = sanitize_header_part(interpolate_template(key.trim(), env).trim());
            if !k.is_empty() {
                let v = sanitize_header_part(&interpolate_template(value, env));
                parts.push(format!("-H {}", shell_single_quote(&format!("{k}: {v}"))));
            }
        }
        ApiAuth::ApiKey {
            location: ApiKeyLocation::Query,
            ..
        } => {
            // Already attached to effective_url.
        }
    }

    let (body_payload, default_ct) = match build_body_payload(&req.body, env) {
        Ok(res) => res,
        Err(_) => {
            // Fallback for export when GraphQL variables are mid-edit invalid JSON.
            match &req.body {
                ApiBody::GraphQL { query, variables } => (
                    Some(format!(
                        "{{\"query\":{},\"variables\":{}}}",
                        serde_json::to_string(&interpolate_template(query, env))
                            .unwrap_or_else(|_| "\"\"".to_string()),
                        interpolate_template(variables, env)
                    )),
                    Some("application/json".to_string()),
                ),
                _ => (None, None),
            }
        }
    };

    if let Some(ct) = default_ct
        && !has_content_type
    {
        let clean_ct = sanitize_header_part(&ct);
        if !clean_ct.is_empty() {
            parts.push(format!(
                "-H {}",
                shell_single_quote(&format!("Content-Type: {clean_ct}"))
            ));
        }
    }

    if let Some(payload) = body_payload {
        parts.push(format!("-d {}", shell_single_quote(&payload)));
    }

    parts.join(" \\\n  ")
}

/// Tokenizes a POSIX shell command string supporting single/double quotes, `$'...'` ANSI-C quotes,
/// backslash escapes, and `\` line continuations.
fn tokenize_shell_command(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut has_token = false;

    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];

        // Line continuation outside quotes: `\<newline>` or `\<CR><LF>`
        if ch == '\\' {
            if i + 1 < chars.len() && chars[i + 1] == '\n' {
                i += 2;
                continue;
            }
            if i + 2 < chars.len() && chars[i + 1] == '\r' && chars[i + 2] == '\n' {
                i += 3;
                continue;
            }
            if i + 1 < chars.len() {
                current.push(chars[i + 1]);
                has_token = true;
                i += 2;
                continue;
            }
            return Err("Dangling trailing backslash in cURL command".to_string());
        }

        if ch.is_whitespace() {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            i += 1;
            continue;
        }

        // ANSI-C quoting: $'...'
        if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '\'' {
            has_token = true;
            i += 2;
            let mut closed = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '\'' {
                    closed = true;
                    i += 1;
                    break;
                }
                if c == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    match next {
                        'n' => current.push('\n'),
                        'r' => current.push('\r'),
                        't' => current.push('\t'),
                        '\\' => current.push('\\'),
                        '\'' => current.push('\''),
                        '"' => current.push('"'),
                        other => {
                            current.push('\\');
                            current.push(other);
                        }
                    }
                    i += 2;
                    continue;
                }
                current.push(c);
                i += 1;
            }
            if !closed {
                return Err("Unterminated $'...' quote in cURL command".to_string());
            }
            continue;
        }

        // Single-quoted literal string: '...'
        if ch == '\'' {
            has_token = true;
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\'' {
                    closed = true;
                    i += 1;
                    break;
                }
                current.push(chars[i]);
                i += 1;
            }
            if !closed {
                return Err("Unterminated single quote in cURL command".to_string());
            }
            continue;
        }

        // Double-quoted string: "..."
        if ch == '"' {
            has_token = true;
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                if c == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if next == '\n' {
                        i += 2;
                        continue;
                    }
                    if next == '\r' && i + 2 < chars.len() && chars[i + 2] == '\n' {
                        i += 3;
                        continue;
                    }
                    if matches!(next, '"' | '\\' | '$' | '`') {
                        current.push(next);
                        i += 2;
                        continue;
                    }
                }
                current.push(c);
                i += 1;
            }
            if !closed {
                return Err("Unterminated double quote in cURL command".to_string());
            }
            continue;
        }

        current.push(ch);
        has_token = true;
        i += 1;
    }

    if has_token {
        tokens.push(current);
    }

    Ok(tokens)
}

/// Parses a `curl` command (single-line or multiline with `\`) into an [`ApiRequest`].
pub fn import_from_curl(input: &str) -> Result<ApiRequest, String> {
    let tokens = tokenize_shell_command(input)?;
    if tokens.is_empty() {
        return Err("cURL command is empty".to_string());
    }

    let mut idx = 0;
    if tokens[0].eq_ignore_ascii_case("curl") {
        idx = 1;
    }

    let mut explicit_method: Option<HttpMethod> = None;
    let mut force_get = false;
    let mut raw_url: Option<String> = None;
    let mut headers: Vec<KeyValueRow> = Vec::new();
    let mut auth = ApiAuth::None;
    let mut data_parts: Vec<String> = Vec::new();
    let mut used_data_urlencode = false;
    let mut follow_redirects = true;
    let mut timeout_ms = DEFAULT_API_TIMEOUT_MS;
    let mut positional_only = false;

    while idx < tokens.len() {
        let tok = &tokens[idx];

        if positional_only {
            if raw_url.is_none() {
                raw_url = Some(tok.clone());
            }
            idx += 1;
            continue;
        }

        if tok == "--" {
            positional_only = true;
            idx += 1;
            continue;
        }

        match tok.as_str() {
            "-X" | "--request" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing HTTP method after -X/--request".to_string())?;
                explicit_method = Some(HttpMethod::from_str_lossy(val));
            }
            "-H" | "--header" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing header value after -H/--header".to_string())?;
                apply_imported_header(val, &mut headers, &mut auth);
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| format!("Missing request body after {tok}"))?;
                data_parts.push(val.clone());
            }
            "--data-urlencode" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing value after --data-urlencode".to_string())?;
                used_data_urlencode = true;
                data_parts.push(val.clone());
            }
            "-u" | "--user" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing credentials after -u/--user".to_string())?;
                let (username, password) = match val.split_once(':') {
                    Some((u, p)) => (u.to_string(), p.to_string()),
                    None => (val.clone(), String::new()),
                };
                auth = ApiAuth::Basic { username, password };
            }
            "--url" => {
                idx += 1;
                let val = tokens
                    .get(idx)
                    .ok_or_else(|| "Missing URL after --url".to_string())?;
                raw_url = Some(val.clone());
            }
            "-G" | "--get" => {
                force_get = true;
            }
            "-I" | "--head" => {
                explicit_method = Some(HttpMethod::Head);
            }
            "-L" | "--location" => {
                follow_redirects = true;
            }
            "-m" | "--max-time" => {
                idx += 1;
                if let Some(val) = tokens.get(idx)
                    && let Ok(secs) = val.parse::<f64>()
                    && secs > 0.0
                {
                    timeout_ms = (secs * 1000.0).round() as u64;
                }
            }
            "-A" | "--user-agent" => {
                idx += 1;
                if let Some(val) = tokens.get(idx) {
                    headers.push(KeyValueRow::new("User-Agent", val));
                }
            }
            "-e" | "--referer" => {
                idx += 1;
                if let Some(val) = tokens.get(idx) {
                    headers.push(KeyValueRow::new("Referer", val));
                }
            }
            "-b" | "--cookie" => {
                idx += 1;
                if let Some(val) = tokens.get(idx) {
                    headers.push(KeyValueRow::new("Cookie", val));
                }
            }
            // Known curl flags that take a single argument we safely skip
            "-o" | "--output" | "--connect-timeout" | "-x" | "--proxy" | "--resolve"
            | "--cacert" | "--cert" | "--key" | "-c" | "--cookie-jar" | "-D"
            | "--dump-header" | "-w" | "--write-out" => {
                idx += 1;
            }
            // Attached short forms like `-XPOST`, `-HAccept: application/json`, `-uuser:pass`
            _ if tok.starts_with("-X") && tok.len() > 2 => {
                explicit_method = Some(HttpMethod::from_str_lossy(&tok[2..]));
            }
            _ if tok.starts_with("-H") && tok.len() > 2 => {
                apply_imported_header(&tok[2..], &mut headers, &mut auth);
            }
            _ if tok.starts_with("-d") && tok.len() > 2 => {
                data_parts.push(tok[2..].to_string());
            }
            _ if tok.starts_with("-u") && tok.len() > 2 => {
                let val = &tok[2..];
                let (username, password) = match val.split_once(':') {
                    Some((u, p)) => (u.to_string(), p.to_string()),
                    None => (val.to_string(), String::new()),
                };
                auth = ApiAuth::Basic { username, password };
            }
            // Long flags with `=` syntax
            _ if tok.starts_with("--request=") => {
                explicit_method = Some(HttpMethod::from_str_lossy(&tok["--request=".len()..]));
            }
            _ if tok.starts_with("--header=") => {
                apply_imported_header(&tok["--header=".len()..], &mut headers, &mut auth);
            }
            _ if tok.starts_with("--url=") => {
                raw_url = Some(tok["--url=".len()..].to_string());
            }
            _ if tok.starts_with("--data=") => {
                data_parts.push(tok["--data=".len()..].to_string());
            }
            _ if tok.starts_with("--data-raw=") => {
                data_parts.push(tok["--data-raw=".len()..].to_string());
            }
            _ if tok.starts_with("--data-binary=") => {
                data_parts.push(tok["--data-binary=".len()..].to_string());
            }
            _ if tok.starts_with("--user=") => {
                let val = &tok["--user=".len()..];
                let (username, password) = match val.split_once(':') {
                    Some((u, p)) => (u.to_string(), p.to_string()),
                    None => (val.to_string(), String::new()),
                };
                auth = ApiAuth::Basic { username, password };
            }
            // Other boolean flags like -s, -S, -v, -k, --compressed, --http2
            _ if tok.starts_with('-') => {}
            // Positional URL
            _ => {
                if raw_url.is_none() {
                    raw_url = Some(tok.clone());
                }
            }
        }

        idx += 1;
    }

    let url_raw = raw_url.ok_or_else(|| "No URL found in cURL command".to_string())?;
    let (base_url, mut params) = parse_query_params_from_url(&url_raw);

    let method = if force_get {
        HttpMethod::Get
    } else if let Some(m) = explicit_method {
        m
    } else if !data_parts.is_empty() {
        HttpMethod::Post
    } else {
        HttpMethod::Get
    };

    let body = if data_parts.is_empty() {
        ApiBody::None
    } else if force_get {
        // `-G` attaches `-d` fields to query params.
        for part in &data_parts {
            for pair in part.split('&') {
                if pair.is_empty() {
                    continue;
                }
                let (k, v) = match pair.split_once('=') {
                    Some((k, v)) => (url_decode_component(k), url_decode_component(v)),
                    None => (url_decode_component(pair), String::new()),
                };
                if !k.is_empty() {
                    params.push(KeyValueRow::new(k, v));
                }
            }
        }
        ApiBody::None
    } else {
        let combined = data_parts.join("&");
        let content_type = headers
            .iter()
            .find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.to_ascii_lowercase())
            .unwrap_or_default();

        classify_imported_body(&combined, &content_type, used_data_urlencode)
    };

    let name = derive_request_name(method, &base_url);

    Ok(ApiRequest {
        id: Uuid::new_v4().to_string(),
        name,
        collection_id: None,
        method,
        url: base_url,
        params,
        headers,
        auth,
        body,
        timeout_ms,
        follow_redirects,
    })
}

fn apply_imported_header(raw: &str, headers: &mut Vec<KeyValueRow>, auth: &mut ApiAuth) {
    let Some((raw_k, raw_v)) = raw.split_once(':') else {
        return;
    };
    let key = raw_k.trim();
    let value = raw_v.trim();
    if key.is_empty() {
        return;
    }

    if key.eq_ignore_ascii_case("authorization") && matches!(auth, ApiAuth::None) {
        if let Some(rest) = strip_prefix_ignore_ascii_case(value, "bearer ") {
            *auth = ApiAuth::Bearer {
                token: rest.trim().to_string(),
            };
            return;
        }
        if let Some(rest) = strip_prefix_ignore_ascii_case(value, "basic ")
            && let Some(decoded_bytes) = decode_base64(rest.trim())
            && let Ok(decoded_str) = String::from_utf8(decoded_bytes)
        {
            let (u, p) = match decoded_str.split_once(':') {
                Some((u, p)) => (u.to_string(), p.to_string()),
                None => (decoded_str, String::new()),
            };
            *auth = ApiAuth::Basic {
                username: u,
                password: p,
            };
            return;
        }
    }

    headers.push(KeyValueRow::new(key, value));
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn classify_imported_body(
    combined: &str,
    content_type_lower: &str,
    used_data_urlencode: bool,
) -> ApiBody {
    if used_data_urlencode || content_type_lower.contains("application/x-www-form-urlencoded") {
        let mut rows = Vec::new();
        for pair in combined.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (url_decode_component(k), url_decode_component(v)),
                None => (url_decode_component(pair), String::new()),
            };
            if !k.is_empty() {
                rows.push(KeyValueRow::new(k, v));
            }
        }
        return ApiBody::FormUrlEncoded { rows };
    }

    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(combined.trim()) {
        if let Some(obj) = parsed.as_object()
            && let Some(query_str) = obj.get("query").and_then(|v| v.as_str())
            && obj
                .keys()
                .all(|k| matches!(k.as_str(), "query" | "variables" | "operationName"))
        {
            let variables = obj
                .get("variables")
                .map(|v| serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".to_string()))
                .unwrap_or_else(|| "{}".to_string());
            return ApiBody::GraphQL {
                query: query_str.to_string(),
                variables,
            };
        }
        return ApiBody::Json {
            content: combined.to_string(),
        };
    }

    if content_type_lower.contains("json") {
        return ApiBody::Json {
            content: combined.to_string(),
        };
    }

    let ct = if content_type_lower.is_empty() {
        "text/plain".to_string()
    } else {
        content_type_lower.to_string()
    };
    ApiBody::Raw {
        content: combined.to_string(),
        content_type: ct,
    }
}

fn derive_request_name(method: HttpMethod, base_url: &str) -> String {
    let without_scheme = base_url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(base_url);
    let trimmed = without_scheme.trim_end_matches('/');
    if trimmed.is_empty() {
        return format!("{} Request", method.as_str());
    }
    if let Some((_, path)) = trimmed.split_once('/')
        && !path.is_empty()
    {
        return format!("{} /{path}", method.as_str());
    }
    format!("{} {trimmed}", method.as_str())
}

// ============================================================================
// Atomic Persistence
// ============================================================================

/// Returns `<root_dir>/.term-emu/api-client.json`.
pub fn api_store_path(root_dir: &Path) -> PathBuf {
    root_dir.join(".term-emu").join("api-client.json")
}

/// Loads the workspace API Client store from `<root_dir>/.term-emu/api-client.json`.
///
/// Falls back to [`ApiWorkspaceStore::seeded_default`] if the file does not exist,
/// exceeds [`MAX_API_STORE_BYTES`], or fails to parse.
pub fn load_api_store(root_dir: &Path) -> ApiWorkspaceStore {
    let path = api_store_path(root_dir);
    let Ok(meta) = fs::metadata(&path) else {
        return ApiWorkspaceStore::seeded_default();
    };
    if !meta.is_file() || meta.len() > MAX_API_STORE_BYTES {
        return ApiWorkspaceStore::seeded_default();
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return ApiWorkspaceStore::seeded_default();
    };
    let Ok(mut store) = serde_json::from_str::<ApiWorkspaceStore>(&raw) else {
        return ApiWorkspaceStore::seeded_default();
    };
    store.sanitize();
    store
}

/// Atomically persists the workspace API Client store to `<root_dir>/.term-emu/api-client.json`.
pub fn save_api_store(root_dir: &Path, store: &ApiWorkspaceStore) -> Result<(), String> {
    let path = api_store_path(root_dir);
    let parent = path
        .parent()
        .ok_or_else(|| format!("API store path {} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|err| format!("Failed to create directory {}: {err}", parent.display()))?;

    let json = serde_json::to_string_pretty(store)
        .map_err(|err| format!("Failed to serialize API Client store: {err}"))?;

    let tmp_name = format!(
        "api-client.json.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);

    write_file_private(&tmp_path, json.as_bytes())
        .map_err(|err| format!("Failed to write temp API store {}: {err}", tmp_path.display()))?;

    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to atomically move API store into {}: {err}",
            path.display()
        ));
    }

    Ok(())
}

#[cfg(unix)]
fn write_file_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(not(unix))]
fn write_file_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    fs::write(path, bytes)
}

// ============================================================================
// Native Cancellable HTTP Executor
// ============================================================================

/// Thread-safe handle allowing an in-flight [`execute_api_request`] call to be cancelled cleanly.
#[derive(Debug, Clone, Default)]
pub struct ApiRequestCancelHandle {
    pid: Arc<Mutex<Option<u32>>>,
    cancelled: Arc<AtomicBool>,
}

impl ApiRequestCancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Marks the request cancelled and terminates the underlying `curl` child process if running.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid_opt = *self.pid.lock();
        if let Some(pid) = pid_opt {
            terminate_pid(pid);
        }
    }

    fn set_pid(&self, pid: Option<u32>) {
        *self.pid.lock() = pid;
    }
}

#[cfg(unix)]
fn terminate_pid(pid: u32) {
    let _ = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn terminate_pid(_pid: u32) {}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct PidClearGuard<'a>(Option<&'a ApiRequestCancelHandle>);

impl Drop for PidClearGuard<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            handle.set_pid(None);
        }
    }
}

fn escape_curl_config_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\r' | '\n' | '\0' => {}
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            _ => out.push(ch),
        }
    }
    out
}

fn build_curl_config_contents(url: &str, headers: &[(String, String)]) -> String {
    let mut cfg = String::new();
    cfg.push_str("url = \"");
    cfg.push_str(&escape_curl_config_value(url));
    cfg.push_str("\"\n");
    for (k, v) in headers {
        let line = format!("{k}: {v}");
        cfg.push_str("header = \"");
        cfg.push_str(&escape_curl_config_value(&line));
        cfg.push_str("\"\n");
    }
    cfg
}

fn build_curl_cli_args(
    req: &ApiRequest,
    timeout_secs: &str,
    headers_file_path: &Path,
    config_file_path: &Path,
    has_body: bool,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "--silent".into(),
        "--show-error".into(),
        "--no-buffer".into(),
        "--globoff".into(),
        "--proto".into(),
        "=http,https".into(),
        "--proto-redir".into(),
        "=http,https".into(),
        "--max-time".into(),
        timeout_secs.into(),
    ];

    if req.follow_redirects {
        args.push("--location".into());
    }

    if req.method == HttpMethod::Head {
        args.push("--head".into());
    } else {
        args.push("-X".into());
        args.push(req.method.as_str().into());
    }

    args.push("--dump-header".into());
    args.push(headers_file_path.as_os_str().to_os_string());
    args.push("-w".into());
    args.push(CURL_WRITE_OUT_FORMAT.into());
    args.push("--config".into());
    args.push(config_file_path.as_os_str().to_os_string());

    if has_body {
        args.push("--data-binary".into());
        args.push("@-".into());
    }

    args
}

fn split_curl_stderr_meta(raw_stderr: &str) -> (String, Option<ParsedCurlMeta>) {
    if let Some((err_part, meta_part)) = raw_stderr.rsplit_once(CURL_META_SENTINEL) {
        return (err_part.trim().to_string(), parse_curl_meta(meta_part));
    }
    if let Some((err_part, meta_part)) = raw_stderr.rsplit_once(CURL_META_PREFIX) {
        return (err_part.trim().to_string(), parse_curl_meta(meta_part));
    }
    (raw_stderr.trim().to_string(), None)
}

fn read_bounded_stdout<R: Read>(mut reader: R, max_bytes: usize) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if n <= remaining {
                    buf.extend_from_slice(&chunk[..n]);
                } else {
                    buf.extend_from_slice(&chunk[..remaining]);
                    truncated = true;
                    break;
                }
            }
            Err(_) => break,
        }
    }
    (buf, truncated)
}

fn read_bounded_stderr_preserving_tail<R: Read>(mut reader: R) -> String {
    const HEAD_CAP: usize = 64 * 1024;
    const TAIL_KEEP: usize = 8 * 1024;
    const TAIL_HIGH_WATER: usize = 16 * 1024;

    let mut head = Vec::new();
    let mut tail = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let slice = &chunk[..n];
                let head_remaining = HEAD_CAP.saturating_sub(head.len());
                if head_remaining > 0 {
                    let take = slice.len().min(head_remaining);
                    head.extend_from_slice(&slice[..take]);
                    if take < slice.len() {
                        tail.extend_from_slice(&slice[take..]);
                    }
                } else {
                    tail.extend_from_slice(slice);
                }
                if tail.len() > TAIL_HIGH_WATER {
                    let excess = tail.len() - TAIL_KEEP;
                    tail.drain(..excess);
                }
            }
            Err(_) => break,
        }
    }
    if !tail.is_empty() {
        head.extend_from_slice(&tail);
    }
    String::from_utf8_lossy(&head).into_owned()
}

/// Executes an [`ApiRequest`] directly via `curl` (no shell), passing the URL and all headers
/// through a `0o600` temp config file (zero secrets in argv), piping any request body over `stdin`,
/// bounding stdout to [`MAX_API_RESPONSE_BYTES`], capturing exact HTTP timing metrics via stderr,
/// and supporting cancellation.
pub fn execute_api_request(
    req: &ApiRequest,
    env: Option<&ApiEnvironment>,
    cancel_handle: Option<&ApiRequestCancelHandle>,
) -> ApiResponse {
    let started = Instant::now();

    if cancel_handle.is_some_and(ApiRequestCancelHandle::is_cancelled) {
        return ApiResponse::error_response("Request cancelled", &req.url, 0.0);
    }

    let raw_effective_url = build_effective_url(&req.url, &req.params, &req.auth, env);
    let validated_url = match validate_api_url(&raw_effective_url) {
        Ok(u) => u,
        Err(err) => {
            return ApiResponse::error_response(
                err,
                raw_effective_url,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
    };

    let (body_payload, default_content_type) = match build_body_payload(&req.body, env) {
        Ok(pair) => pair,
        Err(err) => {
            return ApiResponse::error_response(
                err,
                validated_url,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
    };

    // Assemble sanitized headers.
    let mut final_headers: Vec<(String, String)> = Vec::new();
    let mut has_auth_header = false;
    let mut has_content_type = false;

    for row in &req.headers {
        if !row.enabled {
            continue;
        }
        let k = sanitize_header_part(interpolate_template(row.key.trim(), env).trim());
        if k.is_empty() {
            continue;
        }
        let v = sanitize_header_part(&interpolate_template(&row.value, env));
        if k.eq_ignore_ascii_case("authorization") {
            has_auth_header = true;
        }
        if k.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        final_headers.push((k, v));
    }

    match &req.auth {
        ApiAuth::None => {}
        ApiAuth::Bearer { token } => {
            if !has_auth_header {
                let resolved = sanitize_header_part(&interpolate_template(token, env));
                if !resolved.is_empty() {
                    final_headers.push(("Authorization".to_string(), format!("Bearer {resolved}")));
                }
            }
        }
        ApiAuth::Basic { username, password } => {
            if !has_auth_header {
                let user = interpolate_template(username, env);
                let pass = interpolate_template(password, env);
                let encoded = encode_base64(format!("{user}:{pass}").as_bytes());
                final_headers.push(("Authorization".to_string(), format!("Basic {encoded}")));
            }
        }
        ApiAuth::ApiKey {
            key,
            value,
            location: ApiKeyLocation::Header,
        } => {
            let k = sanitize_header_part(interpolate_template(key.trim(), env).trim());
            if !k.is_empty() {
                let v = sanitize_header_part(&interpolate_template(value, env));
                final_headers.push((k, v));
            }
        }
        ApiAuth::ApiKey {
            location: ApiKeyLocation::Query,
            ..
        } => {}
    }

    if let Some(ct) = default_content_type
        && !has_content_type
    {
        let clean_ct = sanitize_header_part(&ct);
        if !clean_ct.is_empty() {
            final_headers.push(("Content-Type".to_string(), clean_ct));
        }
    }

    // Unique 0o600 temp files for `--dump-header` and `--config`, guaranteed cleanup via RAII drop guards.
    let headers_file_path = std::env::temp_dir().join(format!(
        "term-emu-api-hdr-{}-{}.txt",
        std::process::id(),
        Uuid::new_v4()
    ));
    let _headers_guard = TempFileGuard(headers_file_path.clone());
    if let Err(err) = write_file_private(&headers_file_path, b"") {
        return ApiResponse::error_response(
            format!("Failed to prepare temporary headers file: {err}"),
            validated_url,
            started.elapsed().as_secs_f64() * 1000.0,
        );
    }

    let config_file_path = std::env::temp_dir().join(format!(
        "term-emu-api-cfg-{}-{}.cfg",
        std::process::id(),
        Uuid::new_v4()
    ));
    let _config_guard = TempFileGuard(config_file_path.clone());
    let config_contents = build_curl_config_contents(&validated_url, &final_headers);
    if let Err(err) = write_file_private(&config_file_path, config_contents.as_bytes()) {
        return ApiResponse::error_response(
            format!("Failed to prepare temporary curl config file: {err}"),
            validated_url,
            started.elapsed().as_secs_f64() * 1000.0,
        );
    }

    let timeout_secs = format!("{:.3}", (req.timeout_ms.max(100) as f64) / 1000.0);
    let body_bytes = body_payload.map(String::into_bytes);
    let cli_args = build_curl_cli_args(
        req,
        &timeout_secs,
        &headers_file_path,
        &config_file_path,
        body_bytes.is_some(),
    );

    let mut cmd = Command::new("curl");
    cmd.args(&cli_args)
        .stdin(if body_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return ApiResponse::error_response(
                format!("Failed to launch curl: {err}"),
                validated_url,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
    };

    let _pid_guard = PidClearGuard(cancel_handle);
    if let Some(handle) = cancel_handle {
        handle.set_pid(Some(child.id()));
        if handle.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return ApiResponse::error_response(
                "Request cancelled",
                validated_url,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
    }

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = thread::spawn(move || -> (Vec<u8>, bool) {
        match stdout_pipe {
            Some(reader) => read_bounded_stdout(reader, MAX_API_RESPONSE_BYTES),
            None => (Vec::new(), false),
        }
    });

    let stderr_handle = thread::spawn(move || -> String {
        match stderr_pipe {
            Some(reader) => read_bounded_stderr_preserving_tail(reader),
            None => String::new(),
        }
    });

    // Write body on a helper thread so large payloads cannot deadlock stdout/stderr pipes.
    let stdin_writer = if let (Some(bytes), Some(mut stdin)) = (body_bytes, child.stdin.take()) {
        Some(thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        }))
    } else {
        None
    };

    let status = match child.wait() {
        Ok(s) => s,
        Err(err) => {
            if let Some(handle) = stdin_writer {
                let _ = handle.join();
            }
            let _ = stdout_handle.join();
            let _ = stderr_handle.join();
            return ApiResponse::error_response(
                format!("Failed while waiting for curl: {err}"),
                validated_url,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
    };

    if let Some(handle) = stdin_writer {
        let _ = handle.join();
    }
    let (stdout_bytes, truncated) = stdout_handle.join().unwrap_or_else(|_| (Vec::new(), false));
    let raw_stderr_full = stderr_handle.join().unwrap_or_default();

    let wall_elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    if cancel_handle.is_some_and(ApiRequestCancelHandle::is_cancelled) {
        return ApiResponse::error_response("Request cancelled", validated_url, wall_elapsed_ms);
    }

    let body_str = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let (raw_stderr, meta_opt) = split_curl_stderr_meta(&raw_stderr_full);

    let raw_headers_file = fs::read_to_string(&headers_file_path).unwrap_or_default();
    let (hdr_status_code, parsed_status_text, response_headers) =
        parse_curl_headers_file(&raw_headers_file);

    let (mut status_code, timings, size_download, redirect_count, effective_url) = match meta_opt {
        Some(meta) => {
            let total_ms = if meta.total_ms > 0.0 {
                meta.total_ms
            } else {
                wall_elapsed_ms
            };
            let t = ApiTimings {
                dns_ms: meta.dns_ms,
                connect_ms: meta.connect_ms,
                tls_ms: meta.tls_ms,
                ttfb_ms: meta.ttfb_ms,
                total_ms,
            };
            let eff = if meta.effective_url.is_empty() {
                validated_url.clone()
            } else {
                meta.effective_url
            };
            (
                meta.status_code,
                t,
                meta.size_download,
                meta.redirect_count,
                eff,
            )
        }
        None => (
            0,
            ApiTimings {
                total_ms: wall_elapsed_ms,
                ..ApiTimings::default()
            },
            body_str.len(),
            0,
            validated_url.clone(),
        ),
    };

    if status_code == 0 && hdr_status_code != 0 {
        status_code = hdr_status_code;
    }

    let status_text = if !parsed_status_text.is_empty() {
        parsed_status_text
    } else {
        http_status_reason(status_code).to_string()
    };

    let content_type = response_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();

    let body = if req.method == HttpMethod::Head {
        String::new()
    } else {
        body_str
    };

    let size_bytes = if size_download > 0 {
        size_download.max(body.len())
    } else {
        body.len()
    };

    let pretty_body = if !truncated && !body.trim().is_empty() {
        prettify_json(&body).ok()
    } else {
        None
    };

    let error = if !status.success() && status_code == 0 {
        if raw_stderr.is_empty() {
            Some(format!(
                "curl exited with status {}",
                status
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "signal".to_string())
            ))
        } else {
            Some(raw_stderr)
        }
    } else {
        None
    };

    ApiResponse {
        status_code,
        status_text,
        headers: response_headers,
        body,
        pretty_body,
        content_type,
        size_bytes,
        timings,
        redirect_count,
        effective_url,
        truncated,
        error,
    }
}

struct ParsedCurlMeta {
    status_code: u16,
    dns_ms: f64,
    connect_ms: f64,
    tls_ms: f64,
    ttfb_ms: f64,
    total_ms: f64,
    size_download: usize,
    redirect_count: u32,
    effective_url: String,
}

fn parse_curl_meta(raw: &str) -> Option<ParsedCurlMeta> {
    let fields: Vec<&str> = raw.trim_end_matches(['\r', '\n']).split('\t').collect();
    if fields.len() < 9 {
        return None;
    }

    let status_code = fields[0].trim().parse::<u16>().unwrap_or(0);
    let namelookup_s = fields[1].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
    let connect_s = fields[2].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
    let appconnect_s = fields[3].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
    let starttransfer_s = fields[4].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
    let total_s = fields[5].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
    let size_download = fields[6].trim().parse::<usize>().unwrap_or(0);
    let redirect_count = fields[7].trim().parse::<u32>().unwrap_or(0);
    let effective_url = fields[8].trim().to_string();

    let dns_ms = namelookup_s * 1000.0;
    let connect_ms = (connect_s - namelookup_s).max(0.0) * 1000.0;
    let tls_ms = if appconnect_s > 0.0 {
        (appconnect_s - connect_s).max(0.0) * 1000.0
    } else {
        0.0
    };
    let ttfb_ms = starttransfer_s * 1000.0;
    let total_ms = total_s * 1000.0;

    Some(ParsedCurlMeta {
        status_code,
        dns_ms,
        connect_ms,
        tls_ms,
        ttfb_ms,
        total_ms,
        size_download,
        redirect_count,
        effective_url,
    })
}

#[derive(Default)]
struct ParsedHeaderBlock {
    status_code: u16,
    status_text: String,
    headers: Vec<(String, String)>,
}

/// Parses `--dump-header` output, returning `(status_code, status_text, headers)` for the final
/// HTTP response block so redirect chains and `100 Continue` preambles resolve cleanly.
fn parse_curl_headers_file(raw: &str) -> (u16, String, Vec<(String, String)>) {
    let mut blocks: Vec<ParsedHeaderBlock> = Vec::new();
    let mut current_status_code: u16 = 0;
    let mut current_status_text = String::new();
    let mut current_headers: Vec<(String, String)> = Vec::new();
    let mut in_block = false;

    for line in raw.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.starts_with("HTTP/") {
            if in_block {
                blocks.push(ParsedHeaderBlock {
                    status_code: current_status_code,
                    status_text: std::mem::take(&mut current_status_text),
                    headers: std::mem::take(&mut current_headers),
                });
            }
            in_block = true;
            // Format: `HTTP/1.1 200 OK` or `HTTP/2 200`
            let mut parts = trimmed.splitn(3, ' ');
            let _version = parts.next();
            current_status_code = parts
                .next()
                .and_then(|code| code.trim().parse::<u16>().ok())
                .unwrap_or(0);
            current_status_text = parts.next().unwrap_or("").trim().to_string();
        } else if trimmed.is_empty() {
            continue;
        } else if in_block
            && let Some((name, value)) = trimmed.split_once(':')
        {
            let k = name.trim();
            let v = value.trim();
            if !k.is_empty() {
                current_headers.push((k.to_string(), v.to_string()));
            }
        }
    }

    if in_block {
        blocks.push(ParsedHeaderBlock {
            status_code: current_status_code,
            status_text: current_status_text,
            headers: current_headers,
        });
    }

    let final_block = blocks.pop().unwrap_or_default();
    (
        final_block.status_code,
        final_block.status_text,
        final_block.headers,
    )
}

// ============================================================================
// Unit & End-to-End Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn interpolate_template_and_find_vars() {
        let mut disabled = KeyValueRow::new("secret", "hidden");
        disabled.enabled = false;
        let env = ApiEnvironment::new(
            "Dev",
            vec![
                KeyValueRow::new("base_url", "http://localhost:8080"),
                KeyValueRow::new("version", "v2"),
                disabled,
            ],
        );

        let input = "{{ base_url }}/api/{{version}}/items?key={{missing}}&s={{secret}}&v={{version}}";
        assert_eq!(
            find_template_vars(input),
            vec!["base_url", "version", "missing", "secret"]
        );

        let resolved = interpolate_template(input, Some(&env));
        assert_eq!(
            resolved,
            "http://localhost:8080/api/v2/items?key={{missing}}&s={{secret}}&v=v2"
        );

        // None environment preserves all placeholders untouched.
        assert_eq!(interpolate_template(input, None), input);

        // Unclosed braces do not panic and remain untouched.
        assert_eq!(
            interpolate_template("{{base_url}}/{{unclosed", Some(&env)),
            "http://localhost:8080/{{unclosed"
        );
    }

    #[test]
    fn build_effective_url_and_parse_query_params_roundtrip() {
        let env = ApiEnvironment::new("Local", vec![KeyValueRow::new("host", "api.example.com")]);
        let mut disabled_param = KeyValueRow::new("skip", "yes");
        disabled_param.enabled = false;
        let params = vec![
            KeyValueRow::new("q", "hello world"),
            KeyValueRow::new("tag", "rust+gpui"),
            disabled_param,
        ];
        let auth = ApiAuth::ApiKey {
            key: "api_key".to_string(),
            value: "k_123".to_string(),
            location: ApiKeyLocation::Query,
        };

        let built = build_effective_url("https://{{host}}/search#top", &params, &auth, Some(&env));
        assert_eq!(
            built,
            "https://api.example.com/search?q=hello%20world&tag=rust%2Bgpui&api_key=k_123#top"
        );

        let (base, parsed) = parse_query_params_from_url(&built);
        assert_eq!(base, "https://api.example.com/search#top");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].key, "q");
        assert_eq!(parsed[0].value, "hello world");
        assert_eq!(parsed[1].key, "tag");
        assert_eq!(parsed[1].value, "rust+gpui");
        assert_eq!(parsed[2].key, "api_key");
        assert_eq!(parsed[2].value, "k_123");
    }

    #[test]
    fn validate_api_url_normalization_and_security() {
        assert_eq!(
            validate_api_url("https://api.example.com/v1").unwrap(),
            "https://api.example.com/v1"
        );
        assert_eq!(
            validate_api_url("http://127.0.0.1:8080/health").unwrap(),
            "http://127.0.0.1:8080/health"
        );
        assert_eq!(
            validate_api_url("localhost:3000/status").unwrap(),
            "http://localhost:3000/status"
        );
        assert_eq!(
            validate_api_url("127.0.0.1:9000/api").unwrap(),
            "http://127.0.0.1:9000/api"
        );
        assert_eq!(
            validate_api_url("api.example.com/users").unwrap(),
            "https://api.example.com/users"
        );

        assert!(validate_api_url("").is_err());
        assert!(validate_api_url("file:///etc/passwd").is_err());
        assert!(validate_api_url("file:/etc/passwd").is_err());
        assert!(validate_api_url("ftp://example.com/file").is_err());
        assert!(validate_api_url("gopher://127.0.0.1:70/_").is_err());
        assert!(validate_api_url("javascript:alert(1)").is_err());
        assert!(validate_api_url("https://example.com/\r\nX-Injected: 1").is_err());
        assert!(validate_api_url("https://example.com/\nfoo").is_err());
        assert!(validate_api_url("--config=/etc/passwd").is_err());
    }

    #[test]
    fn encode_base64_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foob"), "Zm9vYg==");
        assert_eq!(encode_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(encode_base64(b"user:pass"), "dXNlcjpwYXNz");
    }

    #[test]
    fn curl_export_and_import_roundtrip_variants() {
        // 1. POST JSON + custom header + Bearer auth
        let mut post_req = ApiRequest::new(
            "Create Widget",
            HttpMethod::Post,
            "https://api.example.com/v1/widgets",
        );
        post_req.params = vec![KeyValueRow::new("dry_run", "false")];
        post_req.headers = vec![KeyValueRow::new("X-Trace", "abc-123")];
        post_req.auth = ApiAuth::Bearer {
            token: "tok_secret_99".to_string(),
        };
        post_req.body = ApiBody::Json {
            content: r#"{"name":"Arc","count":3}"#.to_string(),
        };

        let exported = export_to_curl(&post_req, None);
        assert!(exported.contains("-X POST"));
        assert!(exported.contains("Authorization: Bearer tok_secret_99"));
        assert!(exported.contains("Content-Type: application/json"));

        let imported = import_from_curl(&exported).expect("import exported POST");
        assert_eq!(imported.method, HttpMethod::Post);
        assert_eq!(imported.url, "https://api.example.com/v1/widgets");
        assert_eq!(imported.params.len(), 1);
        assert_eq!(imported.params[0].key, "dry_run");
        assert_eq!(imported.params[0].value, "false");
        assert_eq!(
            imported.auth,
            ApiAuth::Bearer {
                token: "tok_secret_99".to_string()
            }
        );
        assert!(
            imported
                .headers
                .iter()
                .any(|h| h.key == "X-Trace" && h.value == "abc-123")
        );
        assert_eq!(
            imported.body,
            ApiBody::Json {
                content: r#"{"name":"Arc","count":3}"#.to_string()
            }
        );

        // 2. Basic Auth + multiline backslash continuation + inferred POST from -d
        let multiline_curl = r#"curl \
  --url "https://api.example.com/login" \
  -u 'alice:p@ss'\''word' \
  -H "X-Client: term-emu" \
  --data-raw '{"hello": "world"}'"#;

        let parsed = import_from_curl(multiline_curl).expect("import multiline curl");
        assert_eq!(parsed.method, HttpMethod::Post);
        assert_eq!(parsed.url, "https://api.example.com/login");
        assert_eq!(
            parsed.auth,
            ApiAuth::Basic {
                username: "alice".to_string(),
                password: "p@ss'word".to_string(),
            }
        );
        assert!(
            parsed
                .headers
                .iter()
                .any(|h| h.key == "X-Client" && h.value == "term-emu")
        );
        assert_eq!(
            parsed.body,
            ApiBody::Json {
                content: r#"{"hello": "world"}"#.to_string()
            }
        );

        // 3. GET with -G and --data-urlencode
        let get_curl = "curl -G https://example.com/items --data-urlencode 'filter=a b'";
        let parsed_get = import_from_curl(get_curl).expect("import -G curl");
        assert_eq!(parsed_get.method, HttpMethod::Get);
        assert_eq!(parsed_get.params.len(), 1);
        assert_eq!(parsed_get.params[0].key, "filter");
        assert_eq!(parsed_get.params[0].value, "a b");
        assert_eq!(parsed_get.body, ApiBody::None);
    }

    #[test]
    fn atomic_persistence_roundtrip_and_seeded_fallback() {
        let tmp = tempfile::tempdir().expect("tempdir");

        // Missing file returns seeded starter workspace.
        let seeded = load_api_store(tmp.path());
        assert_eq!(seeded.collections.len(), 1);
        assert_eq!(seeded.collections[0].name, "Starter API");
        assert!(seeded.requests.len() >= 3);
        assert_eq!(seeded.environments.len(), 1);
        assert_eq!(seeded.environments[0].name, "Local");
        assert!(seeded.active_environment().is_some());
        assert!(seeded.active_request().is_some());

        // Modify, push > 100 history items, save, and reload.
        let mut store = seeded;
        for i in 0..115 {
            store.push_history(ApiHistoryEntry {
                url: format!("https://example.com/item/{i}"),
                status_code: 200,
                ..ApiHistoryEntry::default()
            });
        }
        assert_eq!(store.history.len(), MAX_API_HISTORY_ENTRIES);
        assert_eq!(store.history[0].url, "https://example.com/item/114");

        save_api_store(tmp.path(), &store).expect("save api store");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(api_store_path(tmp.path()))
                .expect("api store metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "api-client.json must be 0o600");
        }
        let reloaded = load_api_store(tmp.path());
        assert_eq!(reloaded, store);
    }

    #[test]
    fn execute_api_request_real_offline_http_roundtrip() {
        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(err) => panic!("bind loopback listener: {err}"),
        };
        listener
            .set_nonblocking(true)
            .expect("set listener nonblocking");
        let addr = listener.local_addr().expect("local addr");

        let server = thread::spawn(move || -> Option<String> {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            let mut stream = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return None;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return None,
                }
            };
            stream
                .set_nonblocking(false)
                .expect("restore blocking stream");
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("set timeout");

            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            // Read until header/body boundary and Content-Length satisfied.
            let mut expected_total: Option<usize> = None;
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&chunk[..n]);
                        if expected_total.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let headers_str = String::from_utf8_lossy(&buf[..pos]);
                            let cl = headers_str
                                .lines()
                                .find_map(|line| {
                                    let (k, v) = line.split_once(':')?;
                                    if k.trim().eq_ignore_ascii_case("content-length") {
                                        v.trim().parse::<usize>().ok()
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or(0);
                            expected_total = Some(pos + 4 + cl);
                        }
                        if let Some(total) = expected_total
                            && buf.len() >= total
                        {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }

            let req_text = String::from_utf8_lossy(&buf).into_owned();
            let response_json = r#"{"ok":true,"echo":"hello-api","items":[1,2,3]}"#;
            let http_response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nX-Custom-Echo: confirmed\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_json.len(),
                response_json
            );
            let _ = stream.write_all(http_response.as_bytes());
            let _ = stream.flush();
            Some(req_text)
        });

        let env = ApiEnvironment::new(
            "Test",
            vec![
                KeyValueRow::new("base", format!("http://127.0.0.1:{}", addr.port())),
                KeyValueRow::new("tok", "live_bearer_xyz"),
            ],
        );

        let mut req = ApiRequest::new("Echo Test", HttpMethod::Post, "{{base}}/v1/echo");
        req.timeout_ms = 3_000;
        req.params = vec![KeyValueRow::new("mode", "fast")];
        req.headers = vec![KeyValueRow::new("X-Test-Header", "arc-client")];
        req.auth = ApiAuth::Bearer {
            token: "{{tok}}".to_string(),
        };
        req.body = ApiBody::Json {
            content: r#"{"ping":"pong"}"#.to_string(),
        };

        let cancel_handle = ApiRequestCancelHandle::new();
        let resp = execute_api_request(&req, Some(&env), Some(&cancel_handle));
        let received = match server.join().expect("server thread") {
            Some(r) => r,
            None => {
                // Network/loopback connections may be blocked in restricted sandboxes.
                assert!(resp.error.is_some());
                return;
            }
        };

        assert!(
            received.starts_with("POST /v1/echo?mode=fast HTTP/1.1"),
            "unexpected request line: {received}"
        );
        assert!(
            received
                .to_ascii_lowercase()
                .contains("authorization: bearer live_bearer_xyz"),
            "missing bearer auth header: {received}"
        );
        assert!(
            received
                .to_ascii_lowercase()
                .contains("x-test-header: arc-client"),
            "missing custom header: {received}"
        );
        assert!(
            received.contains(r#"{"ping":"pong"}"#),
            "missing JSON request body: {received}"
        );

        assert_eq!(resp.error, None);
        assert_eq!(resp.status_code, 200);
        assert_eq!(resp.status_text, "OK");
        assert!(resp.content_type.contains("application/json"));
        assert!(
            resp.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("x-custom-echo") && v == "confirmed")
        );
        assert_eq!(resp.body, r#"{"ok":true,"echo":"hello-api","items":[1,2,3]}"#);
        let pretty = resp.pretty_body.as_deref().expect("pretty JSON");
        assert!(pretty.contains("\n  \"ok\": true,"));
        assert_eq!(resp.size_bytes, resp.body.len());
        assert!(resp.timings.total_ms > 0.0);
        assert_eq!(
            resp.effective_url,
            format!("http://127.0.0.1:{}/v1/echo?mode=fast", addr.port())
        );
    }

    #[test]
    fn parse_redirect_header_blocks_takes_final_response() {
        let raw = "HTTP/1.1 301 Moved Permanently\r\nLocation: /final\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-Final: yes\r\n\r\n";
        let (status_code, status_text, headers) = parse_curl_headers_file(raw);
        assert_eq!(status_code, 200);
        assert_eq!(status_text, "OK");
        assert_eq!(headers.len(), 2);
        assert_eq!(
            headers[0],
            ("Content-Type".to_string(), "application/json".to_string())
        );
        assert_eq!(headers[1], ("X-Final".to_string(), "yes".to_string()));
    }

    #[test]
    fn format_byte_size_and_json_helpers() {
        assert_eq!(format_byte_size(512), "512 B");
        assert_eq!(format_byte_size(2048), "2.0 KB");
        assert_eq!(format_byte_size(1_572_864), "1.50 MB");
        assert_eq!(http_status_reason(200), "OK");
        assert_eq!(http_status_reason(404), "Not Found");
        assert_eq!(http_status_reason(503), "Service Unavailable");

        let pretty = prettify_json(r#"{"a":1,"b":[2,3]}"#).expect("prettify");
        assert!(pretty.contains('\n'));
        let mini = minify_json(&pretty).expect("minify");
        assert_eq!(mini, r#"{"a":1,"b":[2,3]}"#);
    }

    #[test]
    fn curl_config_escaping_argv_redaction_and_bounded_readers() {
        // Escaping quotes, backslashes, tabs, and stripping CR/LF/NUL
        let escaped = escape_curl_config_value("Bearer \"abc\\def\"\t\r\n\0xyz");
        assert_eq!(escaped, "Bearer \\\"abc\\\\def\\\"\\txyz");

        let secret_url = "https://api.example.com/items[0]?token=super_secret_q&raw={{var}}";
        let secret_headers = vec![
            (
                "Authorization".to_string(),
                "Bearer tok_secret_header_999".to_string(),
            ),
            (
                "X-Custom".to_string(),
                "quote \"and\" slash \\ end".to_string(),
            ),
        ];
        let cfg = build_curl_config_contents(secret_url, &secret_headers);
        assert!(cfg.contains("url = \"https://api.example.com/items[0]?token=super_secret_q&raw={{var}}\"\n"));
        assert!(cfg.contains("header = \"Authorization: Bearer tok_secret_header_999\"\n"));
        assert!(cfg.contains("header = \"X-Custom: quote \\\"and\\\" slash \\\\ end\"\n"));

        // CLI argv must enforce protocol locks, globoff, --config, and NEVER expose secrets or URL
        let req = ApiRequest::new("Secret Req", HttpMethod::Post, secret_url);
        let hdr_path = Path::new("/tmp/test-hdr.txt");
        let cfg_path = Path::new("/tmp/test-cfg.cfg");
        let cli_args: Vec<String> = build_curl_cli_args(&req, "5.000", hdr_path, cfg_path, true)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();

        assert!(cli_args.iter().any(|a| a == "--globoff"));
        assert!(cli_args.windows(2).any(|w| w == ["--proto", "=http,https"]));
        assert!(cli_args.windows(2).any(|w| w == ["--proto-redir", "=http,https"]));
        assert!(cli_args.windows(2).any(|w| w == ["--config", "/tmp/test-cfg.cfg"]));
        assert!(cli_args.iter().all(|a| !a.contains("super_secret_q")));
        assert!(cli_args.iter().all(|a| !a.contains("tok_secret_header_999")));
        assert!(cli_args.iter().all(|a| !a.contains("api.example.com")));
        assert!(cli_args.iter().all(|a| a != "--header" && a != "-H"));

        // Bounded stdout reader exact limit vs +1 byte truncation
        let exact = vec![b'x'; 1024];
        let (buf_exact, trunc_exact) = read_bounded_stdout(std::io::Cursor::new(&exact), 1024);
        assert_eq!(buf_exact.len(), 1024);
        assert!(!trunc_exact);

        let over = vec![b'y'; 1025];
        let (buf_over, trunc_over) = read_bounded_stdout(std::io::Cursor::new(&over), 1024);
        assert_eq!(buf_over.len(), 1024);
        assert!(trunc_over);

        // Tail-preserving bounded stderr preserves write-out metadata even after 100 KiB of stderr noise
        let mut huge_stderr = "curl warning line\n".repeat(7000);
        huge_stderr.push_str(
            "\n__TERM_EMU_CURL_META__200\t0.001\t0.002\t0.003\t0.010\t0.025\t20000000\t1\thttps://api.example.com/big\n",
        );
        let captured = read_bounded_stderr_preserving_tail(std::io::Cursor::new(huge_stderr.as_bytes()));
        let (_err_text, meta_opt) = split_curl_stderr_meta(&captured);
        let meta = meta_opt.expect("write-out metadata must survive huge stderr");
        assert_eq!(meta.status_code, 200);
        assert_eq!(meta.size_download, 20_000_000);
        assert_eq!(meta.redirect_count, 1);
        assert_eq!(meta.effective_url, "https://api.example.com/big");

        // Empty error prefix before write-out sentinel parses cleanly with empty error text
        let (clean_err, ok_meta) = split_curl_stderr_meta(
            "\n__TERM_EMU_CURL_META__204\t0.001\t0.002\t0.000\t0.005\t0.006\t0\t0\thttps://api.example.com/ok\n",
        );
        assert!(clean_err.is_empty());
        assert_eq!(ok_meta.expect("ok meta").status_code, 204);
    }
}
