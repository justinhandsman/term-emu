use crate::automations::{hmac_sha256_hex, sha256};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Standard LLM / coding-agent authentication environment variables automatically forwarded
/// from TermEmu's encrypted Secrets Vault into spawned coding agent sessions.
pub const AGENT_API_KEY_ENV_VARS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_OAUTH_TOKEN",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "OPENROUTER_API_KEY",
    "XAI_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "DEEPSEEK_API_KEY",
    "PERPLEXITY_API_KEY",
    "GH_TOKEN",
    "GITHUB_TOKEN",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentApiKeyStatus {
    SavedInVault,
    FromEnvironment,
    Unset,
}

fn agent_env_cache() -> &'static RwLock<Option<Vec<(String, String)>>> {
    static CACHE: OnceLock<RwLock<Option<Vec<(String, String)>>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(None))
}

pub fn invalidate_agent_env_cache() {
    if let Ok(mut guard) = agent_env_cache().write() {
        *guard = None;
    }
}

/// Extracts recognized agent API key / token env vars from a loaded `SecretsVault`.
pub fn collect_agent_env_vars_from_vault(vault: &SecretsVault) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for entry in &vault.entries {
        if !matches!(
            entry.category,
            SecretCategory::ApiKey | SecretCategory::Token | SecretCategory::EnvVar
        ) {
            continue;
        }
        let key = entry.env_var.trim();
        let val = entry.secret.trim();
        if key.is_empty() || val.is_empty() {
            continue;
        }
        if !AGENT_API_KEY_ENV_VARS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(key))
        {
            continue;
        }
        let canonical = key.to_ascii_uppercase();
        if let Some((_, existing)) = out.iter_mut().find(|(k, _)| k == &canonical) {
            *existing = val.to_string();
        } else {
            out.push((canonical, val.to_string()));
        }
    }
    out
}

/// Returns cached agent API key / token `(ENV_VAR, value)` pairs stored in TermEmu's
/// encrypted Secrets Vault, avoiding repeated disk/Keychain reads across agent spawns.
pub fn collect_agent_env_vars() -> Vec<(String, String)> {
    if let Ok(guard) = agent_env_cache().read()
        && let Some(cached) = guard.as_ref()
    {
        return cached.clone();
    }
    let vars = default_vault_path()
        .filter(|p| p.exists())
        .and_then(|p| load_secrets_vault(&p, true).ok())
        .map(|(vault, _)| collect_agent_env_vars_from_vault(&vault))
        .unwrap_or_default();
    if let Ok(mut guard) = agent_env_cache().write() {
        *guard = Some(vars.clone());
    }
    vars
}

/// Upserts an API key entry for `env_var` inside `vault` (matching case-insensitively).
pub fn upsert_agent_api_key_in_vault(
    vault: &mut SecretsVault,
    env_var: &str,
    title: &str,
    api_key: &str,
) -> Result<()> {
    let key_name = env_var.trim().to_ascii_uppercase();
    let secret_val = api_key.trim();
    if key_name.is_empty() {
        return Err(anyhow!("API key environment variable name cannot be empty"));
    }
    if secret_val.is_empty() {
        return Err(anyhow!("API key cannot be empty"));
    }
    let now = now_ms();
    if let Some(existing) = vault
        .entries
        .iter_mut()
        .find(|e| e.env_var.trim().eq_ignore_ascii_case(&key_name))
    {
        existing.secret = secret_val.to_string();
        existing.env_var = key_name;
        existing.category = SecretCategory::ApiKey;
        if existing.title.trim().is_empty() {
            existing.title = title.to_string();
        }
        existing.updated_ms = now;
    } else {
        let mut entry = SecretEntry::new(title, SecretCategory::ApiKey);
        entry.env_var = key_name;
        entry.secret = secret_val.to_string();
        entry.tags = vec!["agent".to_string(), "api-key".to_string()];
        vault.entries.push(entry);
    }
    Ok(())
}

/// Removes any saved API key entry for `env_var` inside `vault`.
pub fn remove_agent_api_key_in_vault(vault: &mut SecretsVault, env_var: &str) -> bool {
    let key_name = env_var.trim();
    let before = vault.entries.len();
    vault
        .entries
        .retain(|e| !e.env_var.trim().eq_ignore_ascii_case(key_name));
    vault.entries.len() != before
}

/// Encrypts and saves an agent API key in TermEmu's default Secrets Vault and updates
/// the process env cache so the next spawned/restarted agent uses it immediately.
pub fn save_agent_api_key(env_var: &str, title: &str, api_key: &str) -> Result<VaultKeySource> {
    let path = default_vault_path().ok_or_else(|| anyhow!("TermEmu vault path unavailable"))?;
    let (mut vault, _) = load_secrets_vault(&path, true)?;
    upsert_agent_api_key_in_vault(&mut vault, env_var, title, api_key)?;
    let source = save_secrets_vault(&path, &vault, true)?;
    if let Ok(mut guard) = agent_env_cache().write() {
        *guard = Some(collect_agent_env_vars_from_vault(&vault));
    }
    Ok(source)
}

/// Removes a saved agent API key from TermEmu's default Secrets Vault.
pub fn clear_agent_api_key(env_var: &str) -> Result<bool> {
    let path = default_vault_path().ok_or_else(|| anyhow!("TermEmu vault path unavailable"))?;
    if !path.exists() {
        invalidate_agent_env_cache();
        return Ok(false);
    }
    let (mut vault, _) = load_secrets_vault(&path, true)?;
    let removed = remove_agent_api_key_in_vault(&mut vault, env_var);
    if removed {
        save_secrets_vault(&path, &vault, true)?;
        if let Ok(mut guard) = agent_env_cache().write() {
            *guard = Some(collect_agent_env_vars_from_vault(&vault));
        }
    }
    Ok(removed)
}

/// Reports whether `env_var` is currently provided by TermEmu's encrypted Vault, the host
/// process environment, or unset.
pub fn agent_api_key_status(env_var: &str) -> AgentApiKeyStatus {
    let target = env_var.trim();
    if collect_agent_env_vars()
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case(target) && !v.trim().is_empty())
    {
        return AgentApiKeyStatus::SavedInVault;
    }
    if std::env::var(target).is_ok_and(|v| !v.trim().is_empty()) {
        return AgentApiKeyStatus::FromEnvironment;
    }
    AgentApiKeyStatus::Unset
}

const VAULT_MAGIC: &str = "TERMEMU_VAULT_V1";
const KEYCHAIN_SERVICE: &str = "com.termemu.secrets.master";
const KEYCHAIN_ACCOUNT: &str = "termemu-vault";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretCategory {
    #[default]
    Login,
    ApiKey,
    Token,
    EnvVar,
    SecureNote,
}

impl SecretCategory {
    pub const ALL: &'static [SecretCategory] = &[
        SecretCategory::Login,
        SecretCategory::ApiKey,
        SecretCategory::Token,
        SecretCategory::EnvVar,
        SecretCategory::SecureNote,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SecretCategory::Login => "Logins",
            SecretCategory::ApiKey => "API Keys",
            SecretCategory::Token => "Tokens",
            SecretCategory::EnvVar => "Env Vars",
            SecretCategory::SecureNote => "Secure Notes",
        }
    }

    pub fn singular(self) -> &'static str {
        match self {
            SecretCategory::Login => "Login",
            SecretCategory::ApiKey => "API Key",
            SecretCategory::Token => "Token",
            SecretCategory::EnvVar => "Env Var",
            SecretCategory::SecureNote => "Secure Note",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretEntry {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub category: SecretCategory,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub env_var: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub created_ms: u64,
    #[serde(default)]
    pub updated_ms: u64,
}

impl SecretEntry {
    pub fn new(title: impl Into<String>, category: SecretCategory) -> Self {
        let now = now_ms();
        Self {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            category,
            username: String::new(),
            secret: String::new(),
            url: String::new(),
            env_var: String::new(),
            notes: String::new(),
            tags: Vec::new(),
            favorite: false,
            created_ms: now,
            updated_ms: now,
        }
    }

    /// Formats an `export KEY='value'` shell snippet when an env var name (or title fallback) exists.
    pub fn shell_export_line(&self) -> String {
        let key = if !self.env_var.trim().is_empty() {
            self.env_var.trim().to_string()
        } else {
            self.title
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        let escaped = self.secret.replace('\'', "'\\''");
        format!("export {key}='{escaped}'")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecretsVault {
    pub version: u32,
    pub entries: Vec<SecretEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedVaultFile {
    magic: String,
    nonce_hex: String,
    ciphertext_hex: String,
    mac_hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultKeySource {
    MacOsKeychain,
    LocalKeyFile,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn default_vault_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("term-emu").join("secrets.vault.json"))
}

fn fallback_key_file_path(vault_path: &Path) -> PathBuf {
    vault_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".vault.key")
}

/// Resolves or creates the 32-byte master key. On macOS, prefers the login Keychain
/// (`security find-generic-password` / `add-generic-password`), falling back to a `0600`
/// local key file if Keychain is inaccessible (e.g. headless CI or restricted sandbox).
pub fn resolve_master_key(vault_path: &Path, allow_keychain: bool) -> Result<([u8; 32], VaultKeySource)> {
    if allow_keychain && cfg!(target_os = "macos") {
        if let Some(key) = read_macos_keychain_key() {
            return Ok((key, VaultKeySource::MacOsKeychain));
        }
        let generated = random_32_bytes();
        if write_macos_keychain_key(&generated) {
            return Ok((generated, VaultKeySource::MacOsKeychain));
        }
    }

    let key_path = fallback_key_file_path(vault_path);
    if let Ok(raw) = fs::read_to_string(&key_path)
        && let Some(bytes) = decode_hex_32(raw.trim())
    {
        return Ok((bytes, VaultKeySource::LocalKeyFile));
    }

    if let Some(parent) = key_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let generated = random_32_bytes();
    fs::write(&key_path, encode_hex(&generated))?;
    set_owner_only_permissions(&key_path);
    Ok((generated, VaultKeySource::LocalKeyFile))
}

fn read_macos_keychain_key() -> Option<[u8; 32]> {
    let out = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_ACCOUNT,
            "-w",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let hex_str = String::from_utf8_lossy(&out.stdout);
    decode_hex_32(hex_str.trim())
}

fn write_macos_keychain_key(key: &[u8; 32]) -> bool {
    let hex_str = encode_hex(key);
    Command::new("/usr/bin/security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            KEYCHAIN_ACCOUNT,
            "-w",
            &hex_str,
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn set_owner_only_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
}

fn random_32_bytes() -> [u8; 32] {
    let a = *Uuid::new_v4().as_bytes();
    let b = *Uuid::new_v4().as_bytes();
    let mut seed = Vec::with_capacity(48);
    seed.extend_from_slice(&a);
    seed.extend_from_slice(&b);
    seed.extend_from_slice(&now_ms().to_le_bytes());
    sha256(&seed)
}

fn random_16_bytes() -> [u8; 16] {
    let full = random_32_bytes();
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    out
}

/// Derives independent encryption and MAC subkeys via domain-separated SHA-256.
fn derive_subkeys(master: &[u8; 32], nonce: &[u8; 16]) -> ([u8; 32], [u8; 32]) {
    let mut enc_in = Vec::with_capacity(64);
    enc_in.extend_from_slice(b"termemu-vault-enc-v1:");
    enc_in.extend_from_slice(master);
    enc_in.extend_from_slice(nonce);
    let enc_key = sha256(&enc_in);

    let mut mac_in = Vec::with_capacity(64);
    mac_in.extend_from_slice(b"termemu-vault-mac-v1:");
    mac_in.extend_from_slice(master);
    mac_in.extend_from_slice(nonce);
    let mac_key = sha256(&mac_in);

    (enc_key, mac_key)
}

/// SHA-256 CTR-mode keystream XOR (authenticated with Encrypt-then-MAC HMAC-SHA256).
fn xor_keystream(enc_key: &[u8; 32], nonce: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut counter: u64 = 0;
    let mut block_in = [0u8; 32 + 16 + 8];
    block_in[..32].copy_from_slice(enc_key);
    block_in[32..48].copy_from_slice(nonce);

    for chunk in data.chunks(32) {
        block_in[48..56].copy_from_slice(&counter.to_be_bytes());
        let ks = sha256(&block_in);
        for (i, &b) in chunk.iter().enumerate() {
            out.push(b ^ ks[i]);
        }
        counter = counter.wrapping_add(1);
    }
    out
}

fn compute_vault_mac(mac_key: &[u8; 32], nonce: &[u8; 16], ciphertext: &[u8]) -> String {
    let mut mac_data = Vec::with_capacity(VAULT_MAGIC.len() + 16 + ciphertext.len());
    mac_data.extend_from_slice(VAULT_MAGIC.as_bytes());
    mac_data.extend_from_slice(nonce);
    mac_data.extend_from_slice(ciphertext);
    hmac_sha256_hex(mac_key, &mac_data)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn encrypt_vault_json(vault: &SecretsVault, master_key: &[u8; 32]) -> Result<String> {
    let plaintext = serde_json::to_vec(vault).context("failed to serialize secrets vault")?;
    let nonce = random_16_bytes();
    let (enc_key, mac_key) = derive_subkeys(master_key, &nonce);
    let ciphertext = xor_keystream(&enc_key, &nonce, &plaintext);
    let mac_hex = compute_vault_mac(&mac_key, &nonce, &ciphertext);

    let envelope = EncryptedVaultFile {
        magic: VAULT_MAGIC.to_string(),
        nonce_hex: encode_hex(&nonce),
        ciphertext_hex: encode_hex(&ciphertext),
        mac_hex,
    };
    serde_json::to_string_pretty(&envelope).context("failed to encode encrypted vault")
}

pub fn decrypt_vault_json(raw: &str, master_key: &[u8; 32]) -> Result<SecretsVault> {
    let envelope: EncryptedVaultFile =
        serde_json::from_str(raw).context("vault file is malformed")?;
    if envelope.magic != VAULT_MAGIC {
        return Err(anyhow!("unsupported vault format: {}", envelope.magic));
    }
    let nonce_vec = decode_hex(&envelope.nonce_hex).ok_or_else(|| anyhow!("invalid vault nonce"))?;
    if nonce_vec.len() != 16 {
        return Err(anyhow!("invalid vault nonce length"));
    }
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&nonce_vec);
    let ciphertext =
        decode_hex(&envelope.ciphertext_hex).ok_or_else(|| anyhow!("invalid vault ciphertext"))?;

    let (enc_key, mac_key) = derive_subkeys(master_key, &nonce);
    let expected_mac = compute_vault_mac(&mac_key, &nonce, &ciphertext);
    if !constant_time_eq(&expected_mac, &envelope.mac_hex) {
        return Err(anyhow!(
            "vault authentication failed (wrong key or tampered file)"
        ));
    }

    let plaintext = xor_keystream(&enc_key, &nonce, &ciphertext);
    let vault: SecretsVault =
        serde_json::from_slice(&plaintext).context("failed to decode decrypted vault JSON")?;
    Ok(vault)
}

pub fn load_secrets_vault(path: &Path, allow_keychain: bool) -> Result<(SecretsVault, VaultKeySource)> {
    let (key, source) = resolve_master_key(path, allow_keychain)?;
    if !path.exists() {
        return Ok((
            SecretsVault {
                version: 1,
                entries: Vec::new(),
            },
            source,
        ));
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read vault {}", path.display()))?;
    let vault = decrypt_vault_json(&raw, &key)?;
    Ok((vault, source))
}

pub fn save_secrets_vault(
    path: &Path,
    vault: &SecretsVault,
    allow_keychain: bool,
) -> Result<VaultKeySource> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let (key, source) = resolve_master_key(path, allow_keychain)?;
    let encoded = encrypt_vault_json(vault, &key)?;
    fs::write(path, encoded)
        .with_context(|| format!("failed to write vault {}", path.display()))?;
    set_owner_only_permissions(path);
    invalidate_agent_env_cache();
    Ok(source)
}

/// Generates a high-entropy password with guaranteed character class diversity.
pub fn generate_strong_password(length: usize, include_symbols: bool) -> String {
    let len = length.clamp(8, 64);
    const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const DIGITS: &[u8] = b"23456789";
    const SYMBOLS: &[u8] = b"!@#$%^&*-_=+?";

    let mut alphabet = Vec::new();
    alphabet.extend_from_slice(LOWER);
    alphabet.extend_from_slice(UPPER);
    alphabet.extend_from_slice(DIGITS);
    if include_symbols {
        alphabet.extend_from_slice(SYMBOLS);
    }

    let mut rng_buf = Vec::with_capacity(len * 2);
    while rng_buf.len() < len * 2 {
        rng_buf.extend_from_slice(&random_32_bytes());
    }

    let mut chars: Vec<char> = Vec::with_capacity(len);
    chars.push(LOWER[rng_buf[0] as usize % LOWER.len()] as char);
    chars.push(UPPER[rng_buf[1] as usize % UPPER.len()] as char);
    chars.push(DIGITS[rng_buf[2] as usize % DIGITS.len()] as char);
    if include_symbols {
        chars.push(SYMBOLS[rng_buf[3] as usize % SYMBOLS.len()] as char);
    }
    let mut idx = 4;
    while chars.len() < len {
        let b = rng_buf[idx % rng_buf.len()];
        chars.push(alphabet[b as usize % alphabet.len()] as char);
        idx += 1;
    }

    // Fisher-Yates shuffle using remaining random bytes
    for i in (1..chars.len()).rev() {
        let r = rng_buf[(len + i) % rng_buf.len()] as usize % (i + 1);
        chars.swap(i, r);
    }
    chars.into_iter().collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn decode_hex_32(s: &str) -> Option<[u8; 32]> {
    let v = decode_hex(s)?;
    if v.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&v);
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_encrypts_authenticates_and_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.vault.json");

        let mut vault = SecretsVault {
            version: 1,
            entries: Vec::new(),
        };
        let mut entry = SecretEntry::new("GitHub Prod", SecretCategory::Login);
        entry.username = "justin@example.com".to_string();
        entry.secret = "s3cr3t-pass-!99".to_string();
        entry.url = "https://github.com/login".to_string();
        vault.entries.push(entry);

        save_secrets_vault(&path, &vault, false).unwrap();

        // Raw file must never contain plaintext secret!
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("s3cr3t-pass-!99"));
        assert!(!raw.contains("justin@example.com"));

        let (loaded, src) = load_secrets_vault(&path, false).unwrap();
        assert_eq!(src, VaultKeySource::LocalKeyFile);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].secret, "s3cr3t-pass-!99");
        assert_eq!(loaded.entries[0].username, "justin@example.com");

        // Tampering ciphertext must fail MAC verification
        let tampered = raw.replace("TERMEMU_VAULT_V1", "TERMEMU_VAULT_V1").replacen(
            "\"ciphertext_hex\": \"",
            "\"ciphertext_hex\": \"ff",
            1,
        );
        let (key, _) = resolve_master_key(&path, false).unwrap();
        assert!(decrypt_vault_json(&tampered, &key).is_err());
    }

    #[test]
    fn password_generator_produces_strong_diverse_passwords() {
        let pw = generate_strong_password(24, true);
        assert_eq!(pw.len(), 24);
        assert!(pw.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pw.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pw.chars().any(|c| c.is_ascii_digit()));
        assert!(pw.chars().any(|c| !c.is_ascii_alphanumeric()));
    }

    #[test]
    fn agent_api_key_vault_helpers_upsert_collect_and_remove() {
        let mut vault = SecretsVault {
            version: 1,
            entries: Vec::new(),
        };
        upsert_agent_api_key_in_vault(&mut vault, "anthropic_api_key", "Anthropic API Key", "sk-ant-test-123")
            .unwrap();
        upsert_agent_api_key_in_vault(&mut vault, "OPENAI_API_KEY", "OpenAI API Key", "sk-proj-456")
            .unwrap();
        // Updating existing key replaces in place without duplicating.
        upsert_agent_api_key_in_vault(&mut vault, "ANTHROPIC_API_KEY", "Anthropic API Key", "sk-ant-updated-789")
            .unwrap();
        assert_eq!(vault.entries.len(), 2);

        let collected = collect_agent_env_vars_from_vault(&vault);
        assert_eq!(collected.len(), 2);
        assert!(collected.contains(&("ANTHROPIC_API_KEY".to_string(), "sk-ant-updated-789".to_string())));
        assert!(collected.contains(&("OPENAI_API_KEY".to_string(), "sk-proj-456".to_string())));

        assert!(remove_agent_api_key_in_vault(&mut vault, "ANTHROPIC_API_KEY"));
        assert!(!remove_agent_api_key_in_vault(&mut vault, "ANTHROPIC_API_KEY"));
        let after = collect_agent_env_vars_from_vault(&vault);
        assert_eq!(after, vec![("OPENAI_API_KEY".to_string(), "sk-proj-456".to_string())]);
    }
}
