//! Windows Credential Manager helper for the Models & Setup UI.
//! API keys are stored masked via `CredManStore` and NEVER logged or returned in plaintext.

use crate::config::{
    credman::CredManStore,
    credentials::{CredentialsStore, SecretValue},
};

/// Live API key status shown next to each provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyStatus {
    #[default]
    NotSet,
    Working,
    Invalid,
    RateLimited,
}

impl KeyStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::NotSet => "Not set",
            Self::Working => "Working",
            Self::Invalid => "Invalid",
            Self::RateLimited => "Rate limited",
        }
    }
}

/// Official "Get free key" signup URL for supported free-tier providers.
pub fn free_key_url_for_provider(provider_id: &str) -> Option<&'static str> {
    match provider_id.trim() {
        "gemini" | "gemini_live" => Some("https://aistudio.google.com/apikey"),
        "groq" => Some("https://console.groq.com/keys"),
        "openrouter" => Some("https://openrouter.ai/keys"),
        "nvidia_nim" => Some("https://build.nvidia.com/explore/discover"),
        "cloudflare" => Some("https://dash.cloudflare.com/profile/api-tokens"),
        _ => None,
    }
}

/// Result of a non-blocking key save/remove operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOpResult {
    Saved { provider_id: String, masked: String },
    Removed { provider_id: String },
    Rejected(&'static str),
    Failed(String),
}

/// Maximum number of API keys stored per provider for automatic quota/rate-limit failover.
pub const MAX_KEYS_PER_PROVIDER: usize = 10;

/// Slot 0 keeps the exact legacy Credential Manager name (`Aries/<CRED_NAME>`) so existing
/// single-key setups, CLI commands, and `aries doctor` stay 100% backward-compatible.
/// Additional keys use `Aries/<CRED_NAME>_2` .. `Aries/<CRED_NAME>_10`.
pub fn key_slot_name(credential_name: &str, slot: usize) -> String {
    if slot == 0 {
        credential_name.to_string()
    } else {
        format!("{credential_name}_{}", slot + 1)
    }
}

/// Mask any secret string for safe UI display (never reveals key material).
pub fn mask_key_indicator(present: bool) -> String {
    if present {
        "•••••••• (saved in Credential Manager)".into()
    } else {
        "Not configured".into()
    }
}

/// Validate a single raw API key without logging or echoing it.
pub fn validate_api_key(raw: &str) -> Result<(), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("API key cannot be empty.");
    }
    if trimmed.contains(['\r', '\n', '\0']) {
        return Err("API key must be a single line with no control characters.");
    }
    if trimmed.len() < 8 {
        return Err("That looks too short to be a valid API key.");
    }
    Ok(())
}

/// Split 1 or more API keys pasted at once (comma, semicolon, or newline separated),
/// validate each one, and deduplicate while preserving input order.
pub fn parse_api_keys(raw: &str) -> Result<Vec<String>, &'static str> {
    let mut keys: Vec<String> = Vec::new();
    for part in raw.split([',', ';', '\r', '\n']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        validate_api_key(trimmed)?;
        if !keys.iter().any(|k| k == trimmed) {
            keys.push(trimmed.to_string());
        }
    }
    if keys.is_empty() {
        return Err("API key cannot be empty.");
    }
    if keys.len() > MAX_KEYS_PER_PROVIDER {
        return Err("You can save up to 10 keys per provider.");
    }
    Ok(keys)
}

/// Load all saved API keys for `credential_name` in slot order (in memory only, never logged).
pub fn load_provider_keys(store: &CredManStore, credential_name: &str) -> Vec<SecretValue> {
    let mut out = Vec::new();
    for slot in 0..MAX_KEYS_PER_PROVIDER {
        let name = key_slot_name(credential_name, slot);
        if let Ok(Some(secret)) = store.lookup(&name) {
            out.push(secret);
        }
    }
    out
}

/// Count how many API keys are saved for `credential_name` without returning key contents.
pub fn count_provider_keys(store: &CredManStore, credential_name: &str) -> usize {
    let mut count = 0;
    for slot in 0..MAX_KEYS_PER_PROVIDER {
        let name = key_slot_name(credential_name, slot);
        if store.lookup(&name).ok().flatten().is_some() {
            count += 1;
        }
    }
    count
}

/// Save one or more comma/semicolon/newline-separated keys into Windows Credential Manager.
/// Appends new unique keys into free slots (`<NAME>`, `<NAME>_2`..`<NAME>_10`) without
/// overwriting existing working keys. Never logs or prints key contents.
pub fn save_provider_key(
    store: &CredManStore,
    provider_id: &str,
    credential_name: &str,
    raw_key: &str,
) -> KeyOpResult {
    let incoming = match parse_api_keys(raw_key) {
        Ok(k) => k,
        Err(msg) => return KeyOpResult::Rejected(msg),
    };
    let mut existing_values: Vec<String> = Vec::new();
    let mut free_slots: Vec<usize> = Vec::new();
    for slot in 0..MAX_KEYS_PER_PROVIDER {
        let name = key_slot_name(credential_name, slot);
        match store.lookup(&name) {
            Ok(Some(secret)) => existing_values.push(secret.expose().to_string()),
            Ok(None) => free_slots.push(slot),
            Err(e) => {
                return KeyOpResult::Failed(format!(
                    "Could not read Windows Credential Manager: {e}"
                ));
            }
        }
    }

    let mut added = 0usize;
    let mut skipped_dups = 0usize;
    let mut free_iter = free_slots.into_iter();
    for raw in incoming {
        if existing_values.iter().any(|k| k == &raw) {
            skipped_dups += 1;
            continue;
        }
        let Some(slot) = free_iter.next() else {
            return KeyOpResult::Failed(format!(
                "Maximum of {MAX_KEYS_PER_PROVIDER} keys already saved for {provider_id}. Remove keys first to add more."
            ));
        };
        let slot_cred = key_slot_name(credential_name, slot);
        let secret = SecretValue::new(raw.clone());
        if let Err(e) = store.store(&slot_cred, &secret) {
            return KeyOpResult::Failed(format!(
                "Could not save key to Windows Credential Manager: {e}"
            ));
        }
        existing_values.push(raw);
        added += 1;
    }

    let total = existing_values.len();
    let masked = if added == 0 && skipped_dups > 0 {
        format!("Already saved ({total} key(s) configured for auto-failover)")
    } else if total > 1 {
        format!("Added {added} key(s) — {total} total saved (auto-failover enabled)")
    } else {
        mask_key_indicator(true)
    };
    KeyOpResult::Saved {
        provider_id: provider_id.into(),
        masked,
    }
}

/// Remove all stored key slots for a provider from Windows Credential Manager.
pub fn remove_provider_key(
    store: &CredManStore,
    provider_id: &str,
    credential_name: &str,
) -> KeyOpResult {
    for slot in 0..MAX_KEYS_PER_PROVIDER {
        let slot_cred = key_slot_name(credential_name, slot);
        if store.lookup(&slot_cred).ok().flatten().is_some()
            && let Err(e) = store.remove(&slot_cred)
        {
            return KeyOpResult::Failed(format!(
                "Could not remove key slot #{} from Windows Credential Manager: {e}",
                slot + 1
            ));
        }
    }
    KeyOpResult::Removed {
        provider_id: provider_id.into(),
    }
}

/// Check whether at least one key is currently saved without exposing its contents.
pub fn has_provider_key(store: &CredManStore, credential_name: &str) -> bool {
    count_provider_keys(store, credential_name) > 0
}

/// Shared pooled HTTP client reused across API key and TTS tests.
pub fn shared_http_client() -> std::sync::Arc<reqwest::Client> {
    static CLIENT: std::sync::OnceLock<std::sync::Arc<reqwest::Client>> =
        std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| {
            std::sync::Arc::new(
                reqwest::Client::builder()
                    .pool_max_idle_per_host(4)
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new()),
            )
        })
        .clone()
}

/// Shared lightweight Tokio runtime for UI background HTTP checks (avoids recreating per call).
fn shared_http_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    static RT: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("aries-ui-http")
            .build()
            .map_err(|e| format!("Could not start test runtime: {e}"))
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// Validate a provider's API key against its live API endpoint (off the UI thread).
/// Never logs, displays, or embeds the API key in URLs or error strings.
pub fn test_provider_key_live(
    provider_id: &str,
    toml_text: &str,
    store: &CredManStore,
) -> Result<String, String> {
    let val = crate::ui::main_vm::cached_models_toml(toml_text)
        .ok_or_else(|| "Could not parse config/models.toml.".to_string())?;
    let entry = val
        .get("providers")
        .and_then(|p| p.get(provider_id))
        .ok_or_else(|| format!("Provider '{provider_id}' was not found in config/models.toml."))?;
    let base_url = entry
        .get("base_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_end_matches('/');
    let adapter = entry
        .get("adapter")
        .and_then(|v| v.as_str())
        .unwrap_or("openai-compat");
    let is_local = entry
        .get("hosting")
        .and_then(|v| v.as_str())
        .is_some_and(|h| h.eq_ignore_ascii_case("local"));
    let cred_name = entry
        .get("credential_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let keys: Vec<Option<SecretValue>> = if is_local {
        vec![None]
    } else {
        let saved = load_provider_keys(store, cred_name);
        if saved.is_empty() {
            return Err(format!(
                "No API key saved for {provider_id}. Save a key first, then click Test."
            ));
        }
        saved.into_iter().map(Some).collect()
    };

    let rt = shared_http_runtime()?;
    rt.block_on(async move {
        let client = shared_http_client();
        let mut ok_count = 0usize;
        let mut issues: Vec<String> = Vec::new();
        let total = keys.len();
        for (idx, key) in keys.into_iter().enumerate() {
            let slot_num = idx + 1;
            let req = match adapter {
                "gemini-http" | "gemini-live" => {
                    let http_base = base_url
                        .strip_prefix("wss://")
                        .map(|rest| format!("https://{rest}"))
                        .or_else(|| {
                            base_url
                                .strip_prefix("ws://")
                                .map(|rest| format!("http://{rest}"))
                        })
                        .unwrap_or_else(|| base_url.to_string());
                    let mut r = client.get(format!("{http_base}/v1beta/models"));
                    if let Some(k) = key.as_ref() {
                        r = r.header("x-goog-api-key", k.expose());
                    }
                    r
                }
                "anthropic" => {
                    let mut r = client
                        .get(format!("{base_url}/v1/models"))
                        .header("anthropic-version", "2023-06-01");
                    if let Some(k) = key.as_ref() {
                        r = r.header("x-api-key", k.expose());
                    }
                    r
                }
                "ollama" => client.get(format!("{base_url}/api/tags")),
                _ => {
                    let mut r = client.get(format!("{base_url}/models"));
                    if let Some(k) = key.as_ref() {
                        r = r.bearer_auth(k.expose());
                    }
                    r
                }
            }
            .timeout(std::time::Duration::from_secs(6));

            match req.send().await {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    match code {
                        200..=299 => ok_count += 1,
                        401 | 403 => issues.push(format!("#{slot_num} rejected (HTTP {code})")),
                        429 => issues.push(format!("#{slot_num} rate-limited (HTTP 429)")),
                        _ => issues.push(format!("#{slot_num} HTTP {code}")),
                    }
                }
                Err(e) => issues.push(format!("#{slot_num} unreachable ({})", e.without_url())),
            }
        }

        if total == 1 {
            return if ok_count == 1 {
                if is_local {
                    Ok(format!("Connected to local {provider_id}."))
                } else {
                    Ok(format!("API key accepted by {provider_id}."))
                }
            } else {
                Err(format!(
                    "{provider_id} key test failed: {}",
                    issues.join(", ")
                ))
            };
        }
        if ok_count == total {
            Ok(format!(
                "All {total} keys accepted by {provider_id} (auto-failover ready)."
            ))
        } else if ok_count > 0 {
            Ok(format!(
                "{ok_count} of {total} keys accepted by {provider_id} ({}).",
                issues.join(", ")
            ))
        } else {
            Err(format!(
                "0 of {total} keys accepted by {provider_id}: {}.",
                issues.join(", ")
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_validation_and_masking_never_leak_secret() {
        assert!(validate_api_key("").is_err());
        assert!(validate_api_key("short").is_err());
        assert!(validate_api_key("valid\nline").is_err());
        assert!(validate_api_key("test-key-1234567890").is_ok());

        let masked = mask_key_indicator(true);
        assert!(masked.contains("Credential Manager"));
        assert!(!masked.contains("test-key"));
    }

    #[test]
    fn credman_disabled_in_tests_returns_none() {
        let store = CredManStore::default();
        assert!(!has_provider_key(&store, "GEMINI_API_KEY"));
    }

    #[test]
    fn parse_api_keys_splits_dedupes_and_validates_multi_key_input() {
        assert_eq!(key_slot_name("GEMINI_API_KEY", 0), "GEMINI_API_KEY");
        assert_eq!(key_slot_name("GEMINI_API_KEY", 1), "GEMINI_API_KEY_2");
        assert_eq!(key_slot_name("GEMINI_API_KEY", 9), "GEMINI_API_KEY_10");

        let parsed = parse_api_keys("key_alpha_11, key_beta_22; key_alpha_11\nkey_gamma_33").unwrap();
        assert_eq!(
            parsed,
            vec!["key_alpha_11", "key_beta_22", "key_gamma_33"]
        );
        assert!(parse_api_keys("key_alpha_11, bad").is_err());
        assert!(parse_api_keys(" , ; \n ").is_err());
        let too_many = (0..11)
            .map(|i| format!("valid_key_{i:02}"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(parse_api_keys(&too_many).is_err());
    }

    #[test]
    fn shared_http_client_reuses_instance() {
        let a = shared_http_client();
        let b = shared_http_client();
        assert!(std::sync::Arc::ptr_eq(&a, &b));
    }
}
