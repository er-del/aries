//! Windows Credential Manager helper for the Models & Setup UI.
//! API keys are stored masked via `CredManStore` and NEVER logged or returned in plaintext.

use crate::config::{
    credman::CredManStore,
    credentials::{CredentialsStore, SecretValue},
};

/// Result of a non-blocking key save/remove operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOpResult {
    Saved { provider_id: String, masked: String },
    Removed { provider_id: String },
    Rejected(&'static str),
    Failed(String),
}

/// Mask any secret string for safe UI display (never reveals key material).
pub fn mask_key_indicator(present: bool) -> String {
    if present {
        "•••••••• (saved in Credential Manager)".into()
    } else {
        "Not configured".into()
    }
}

/// Validate a raw API key without logging or echoing it.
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

/// Save a key atomically into Windows Credential Manager under `Aries/<credential_name>`.
/// Never writes half-saved state and never prints the key.
pub fn save_provider_key(
    store: &CredManStore,
    provider_id: &str,
    credential_name: &str,
    raw_key: &str,
) -> KeyOpResult {
    if let Err(msg) = validate_api_key(raw_key) {
        return KeyOpResult::Rejected(msg);
    }
    let secret = SecretValue::new(raw_key.trim().to_string());
    match store.store(credential_name, &secret) {
        Ok(()) => KeyOpResult::Saved {
            provider_id: provider_id.into(),
            masked: mask_key_indicator(true),
        },
        Err(e) => KeyOpResult::Failed(format!(
            "Could not save key to Windows Credential Manager: {e}"
        )),
    }
}

/// Remove a stored key from Windows Credential Manager.
pub fn remove_provider_key(
    store: &CredManStore,
    provider_id: &str,
    credential_name: &str,
) -> KeyOpResult {
    match store.remove(credential_name) {
        Ok(()) => KeyOpResult::Removed {
            provider_id: provider_id.into(),
        },
        Err(e) => KeyOpResult::Failed(format!(
            "Could not remove key from Windows Credential Manager: {e}"
        )),
    }
}

/// Check whether a key is currently saved without exposing its contents.
pub fn has_provider_key(store: &CredManStore, credential_name: &str) -> bool {
    store.lookup(credential_name).ok().flatten().is_some()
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

    let key = if is_local {
        None
    } else {
        match store.lookup(cred_name) {
            Ok(Some(secret)) => Some(secret),
            _ => {
                return Err(format!(
                    "No API key saved for {provider_id}. Save a key first, then click Test."
                ));
            }
        }
    };

    let rt = shared_http_runtime()?;
    rt.block_on(async move {
        let client = shared_http_client();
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
                    200..=299 if is_local => {
                        Ok(format!("Connected to local {provider_id} (HTTP {code})."))
                    }
                    200..=299 => Ok(format!("API key accepted by {provider_id} (HTTP {code}).")),
                    401 | 403 => Err(format!(
                        "API key rejected by {provider_id} (HTTP {code}). Replace it and try again."
                    )),
                    429 => Err(format!(
                        "{provider_id} rate limit reached (HTTP 429). Key format was recognized."
                    )),
                    _ => Err(format!(
                        "{provider_id} returned HTTP {code} during key verification."
                    )),
                }
            }
            Err(e) => Err(format!(
                "Could not reach {provider_id}: {}",
                e.without_url()
            )),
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
    fn shared_http_client_reuses_instance() {
        let a = shared_http_client();
        let b = shared_http_client();
        assert!(std::sync::Arc::ptr_eq(&a, &b));
    }
}
