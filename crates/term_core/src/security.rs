/// Redacts common secrets (API keys, GitHub/Linear/Slack tokens, AWS access keys,
/// PEM private keys, JWTs, and `password=`/`token=` assignments) from logs, memory,
/// and diagnostic output without requiring a regex crate.
pub fn redact_secrets(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }

    // Redact PEM private key blocks first
    let mut text = redact_pem_blocks(input);

    // Known high-signal secret prefixes
    const PREFIXES: &[&str] = &[
        "sk-ant-",
        "sk-proj-",
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "lin_api_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "AKIA",
        "AIza",
        "eyJhbGciOi",
    ];
    for prefix in PREFIXES {
        text = redact_prefixed_tokens(&text, prefix);
    }

    // Key-value secret assignments like `password=foo`, `api_token: bar`
    for key in ["password=", "api_key=", "api_token=", "secret=", "token="] {
        text = redact_assignment_values(&text, key);
    }

    text
}

fn redact_pem_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find("-----BEGIN ") {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        if let Some(end_rel) = input[start..].find("-----END ") {
            let end_line_start = start + end_rel;
            let end_pos = input[end_line_start..]
                .find("-----")
                .and_then(|first| {
                    input[end_line_start + first + 5..]
                        .find("-----")
                        .map(|second| end_line_start + first + 5 + second + 5)
                })
                .unwrap_or(input.len());
            out.push_str("[REDACTED_PRIVATE_KEY]");
            cursor = end_pos;
        } else {
            out.push_str("[REDACTED_PRIVATE_KEY]");
            return out;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_prefixed_tokens(input: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = input[cursor..].find(prefix) {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        let after_prefix = start + prefix.len();
        let token_len = input[after_prefix..]
            .bytes()
            .take_while(|&b| {
                b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' || b == b'/'
            })
            .count();
        if token_len >= 8 {
            out.push_str(prefix);
            out.push_str("[REDACTED]");
            cursor = after_prefix + token_len;
        } else {
            out.push_str(prefix);
            cursor = after_prefix;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_assignment_values(input: &str, key_eq: &str) -> String {
    let lower = input.to_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(key_eq) {
        let start = cursor + rel;
        let val_start = start + key_eq.len();
        out.push_str(&input[cursor..val_start]);
        let val_len = input[val_start..]
            .bytes()
            .take_while(|&b| !b.is_ascii_whitespace() && b != b'"' && b != b'\'' && b != b'&')
            .count();
        if val_len > 0 {
            out.push_str("[REDACTED]");
            cursor = val_start + val_len;
        } else {
            cursor = val_start;
        }
    }
    out.push_str(&input[cursor..]);
    out
}
