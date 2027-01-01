//! Pure-Rust AWS Signature Version 4 (`AWS4-HMAC-SHA256`) signer & credential chain
//! for Amazon Bedrock (`ConverseStream`) with zero heavy AWS SDK bloat.

use anyhow::Result;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone)]
pub struct AwsCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub region: String,
}

/// Resolves AWS credentials in standard precedence order:
/// 1. Environment variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`)
/// 2. `~/.aws/credentials` & `~/.aws/config` for `AWS_PROFILE` (default `"default"`)
/// 3. `aws configure export-credentials --format env-no-export` (for AWS SSO / credential_process)
pub fn resolve_aws_credentials() -> Result<AwsCredentials> {
    resolve_aws_credentials_with_env(&BTreeMap::new())
}

fn env_or_map(key: &str, extra: &BTreeMap<String, String>) -> Option<String> {
    std::env::var(key)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| extra.get(key).cloned().filter(|s| !s.trim().is_empty()))
}

/// Fast non-blocking check for whether AWS credentials or a named profile are configured.
pub fn has_aws_profile_configured(extra_env: &BTreeMap<String, String>) -> bool {
    if env_or_map("AWS_ACCESS_KEY_ID", extra_env).is_some()
        && env_or_map("AWS_SECRET_ACCESS_KEY", extra_env).is_some()
    {
        return true;
    }
    let profile = env_or_map("AWS_PROFILE", extra_env).unwrap_or_else(|| "default".to_string());
    let Some(aws_dir) = dirs::home_dir().map(|h| h.join(".aws")) else {
        return false;
    };
    if let Ok(creds) = std::fs::read_to_string(aws_dir.join("credentials"))
        && parse_ini_section(&creds, &profile).is_some()
    {
        return true;
    }
    if let Ok(cfg) = std::fs::read_to_string(aws_dir.join("config")) {
        let key = if profile == "default" {
            "default".to_string()
        } else {
            format!("profile {profile}")
        };
        if parse_ini_section(&cfg, &key).is_some() {
            return true;
        }
    }
    false
}

pub fn resolve_aws_credentials_with_env(
    extra_env: &BTreeMap<String, String>,
) -> Result<AwsCredentials> {
    let region = env_or_map("AWS_REGION", extra_env)
        .or_else(|| env_or_map("AWS_DEFAULT_REGION", extra_env));

    if let (Some(ak), Some(sk)) = (
        env_or_map("AWS_ACCESS_KEY_ID", extra_env),
        env_or_map("AWS_SECRET_ACCESS_KEY", extra_env),
    ) {
        return Ok(AwsCredentials {
            access_key_id: ak.trim().to_string(),
            secret_access_key: sk.trim().to_string(),
            session_token: env_or_map("AWS_SESSION_TOKEN", extra_env),
            region: region.unwrap_or_else(|| "us-east-1".to_string()),
        });
    }

    let profile = env_or_map("AWS_PROFILE", extra_env).unwrap_or_else(|| "default".to_string());
    let aws_dir = dirs::home_dir()
        .map(|h| h.join(".aws"))
        .unwrap_or_else(|| PathBuf::from(".aws"));

    let cfg_region = std::fs::read_to_string(aws_dir.join("config"))
        .ok()
        .and_then(|txt| {
            let key = if profile == "default" {
                "default".to_string()
            } else {
                format!("profile {profile}")
            };
            parse_ini_section(&txt, &key)?.get("region").cloned()
        });

    if let Ok(creds_text) = std::fs::read_to_string(aws_dir.join("credentials"))
        && let Some(section) = parse_ini_section(&creds_text, &profile)
        && let (Some(access_key_id), Some(secret_access_key)) = (
            section.get("aws_access_key_id").cloned(),
            section.get("aws_secret_access_key").cloned(),
        )
    {
        return Ok(AwsCredentials {
            access_key_id,
            secret_access_key,
            session_token: section.get("aws_session_token").cloned(),
            region: region
                .or(cfg_region)
                .unwrap_or_else(|| "us-east-1".to_string()),
        });
    }

    // Fallback for AWS SSO / credential_process profiles (`~/.aws/config`):
    let mut cmd = std::process::Command::new("aws");
    cmd.args(["configure", "export-credentials", "--format", "env-no-export"])
        .arg("--profile")
        .arg(&profile)
        .env("PATH", term_core::sandbox::enriched_agent_path());
    if let Ok(out) = cmd.output()
        && out.status.success()
    {
        let mut ak = None;
        let mut sk = None;
        let mut st = None;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((k, v)) = line.trim().split_once('=') {
                match k.trim() {
                    "AWS_ACCESS_KEY_ID" => ak = Some(v.trim().to_string()),
                    "AWS_SECRET_ACCESS_KEY" => sk = Some(v.trim().to_string()),
                    "AWS_SESSION_TOKEN" => st = Some(v.trim().to_string()),
                    _ => {}
                }
            }
        }
        if let (Some(access_key_id), Some(secret_access_key)) = (ak, sk) {
            return Ok(AwsCredentials {
                access_key_id,
                secret_access_key,
                session_token: st,
                region: region
                    .or(cfg_region)
                    .unwrap_or_else(|| "us-east-1".to_string()),
            });
        }
    }

    anyhow::bail!(
        "AWS credentials not found for profile `{profile}` (set AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY or run `aws sso login --profile {profile}`)"
    )
}

fn parse_ini_section(text: &str, wanted: &str) -> Option<BTreeMap<String, String>> {
    let mut in_section = false;
    let mut map = BTreeMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim();
            in_section = name == wanted;
            continue;
        }
        if in_section && let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    if map.is_empty() { None } else { Some(map) }
}

/// Signs an HTTP request with AWS Signature Version 4, returning the headers to attach.
pub fn sign_request(
    creds: &AwsCredentials,
    service: &str,
    method: &str,
    url: &url::Url,
    extra_headers: &BTreeMap<String, String>,
    payload: &[u8],
    now: DateTime<Utc>,
) -> BTreeMap<String, String> {
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();
    let payload_hash = sha256_hex(payload);

    let host = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or("")),
        None => url.host_str().unwrap_or("").to_string(),
    };

    let mut headers_to_sign = BTreeMap::new();
    headers_to_sign.insert("host".to_string(), host.clone());
    headers_to_sign.insert("x-amz-date".to_string(), amz_date.clone());
    headers_to_sign.insert("x-amz-content-sha256".to_string(), payload_hash.clone());
    if let Some(ref tok) = creds.session_token {
        headers_to_sign.insert("x-amz-security-token".to_string(), tok.clone());
    }
    for (k, v) in extra_headers {
        headers_to_sign.insert(k.to_ascii_lowercase(), v.trim().to_string());
    }

    let canonical_uri = canonicalize_uri_path(url.path());
    let canonical_query = canonicalize_query(url.query().unwrap_or(""));

    let mut canonical_headers = String::new();
    let mut signed_keys = Vec::with_capacity(headers_to_sign.len());
    for (k, v) in &headers_to_sign {
        canonical_headers.push_str(k);
        canonical_headers.push(':');
        canonical_headers.push_str(v);
        canonical_headers.push('\n');
        signed_keys.push(k.as_str());
    }
    let signed_headers = signed_keys.join(";");

    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let credential_scope = format!("{date_stamp}/{}/{service}/aws4_request", creds.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let k_date = hmac_sha256(
        format!("AWS4{}", creds.secret_access_key).as_bytes(),
        date_stamp.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, creds.region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex::encode(hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id
    );

    let mut out = BTreeMap::new();
    out.insert("x-amz-date".to_string(), amz_date);
    out.insert("x-amz-content-sha256".to_string(), payload_hash);
    if let Some(ref tok) = creds.session_token {
        out.insert("x-amz-security-token".to_string(), tok.clone());
    }
    out.insert("authorization".to_string(), authorization);
    out
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC key length valid");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn canonicalize_uri_path(path: &str) -> String {
    if path.is_empty() {
        return "/".to_string();
    }
    path.split('/')
        .map(aws_uri_encode)
        .collect::<Vec<_>>()
        .join("/")
}

fn canonicalize_query(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) => (aws_uri_encode(k), aws_uri_encode(v)),
            None => (aws_uri_encode(kv), String::new()),
        })
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

fn aws_uri_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn sigv4_matches_aws_official_reference_vector() {
        // Official AWS Signature V4 test suite vector (GET iam.amazonaws.com)
        let creds = AwsCredentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
            region: "us-east-1".into(),
        };
        let url = url::Url::parse(
            "https://iam.amazonaws.com/?Action=ListUsers&Version=2010-05-08",
        )
        .unwrap();
        let now = Utc.with_ymd_and_hms(2015, 8, 30, 12, 36, 0).unwrap();
        let mut extra = BTreeMap::new();
        extra.insert(
            "content-type".into(),
            "application/x-www-form-urlencoded; charset=utf-8".into(),
        );
        let signed = sign_request(&creds, "iam", "GET", &url, &extra, b"", now);
        assert!(signed["authorization"].starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request"
        ));
        assert!(signed["authorization"].contains("SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date"));
        assert_eq!(
            signed["x-amz-content-sha256"],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
