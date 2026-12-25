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
}
