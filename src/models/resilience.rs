//! Rate-limit backoff, opt-in failover, and first-screenshot disclosure.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::models::{ModelError, registry::ProviderHosting};

/// Exponential backoff settings for HTTP 429 / transient rate-limit responses.
#[derive(Clone, Debug)]
pub struct BackoffPolicy {
    pub max_retries: usize,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub request_timeout: Option<Duration>,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(10),
            request_timeout: Some(Duration::from_secs(45)),
        }
    }
}

impl BackoffPolicy {
    /// Returns the delay to wait before retry `attempt` (0-indexed), honoring
    /// a server-supplied `Retry-After` duration when present.
    pub fn delay_for(&self, attempt: usize, retry_after: Option<Duration>) -> Duration {
        if let Some(server) = retry_after {
            return server.min(self.max_delay);
        }
        let mult = 1u32.checked_shl(attempt as u32).unwrap_or(u32::MAX);
        self.base_delay
            .saturating_mul(mult)
            .min(self.max_delay)
    }
}

/// Parses an integer-seconds `Retry-After` HTTP header value.
pub fn parse_retry_after(header_value: &str) -> Option<Duration> {
    let secs = header_value.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(secs))
}

/// A provider target participating in a failover chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailoverTarget {
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub hosting: ProviderHosting,
}

/// Evaluates whether failover from `primary` to `secondary` is permitted.
#[derive(Clone, Debug)]
pub struct FailoverPolicy {
    pub primary: FailoverTarget,
    pub secondary: Option<FailoverTarget>,
    /// Explicitly false by default: local models never fail over to hosted ones
    /// without the user's consent.
    pub allow_local_to_cloud_failover: bool,
}

impl FailoverPolicy {
    pub fn new(primary: FailoverTarget) -> Self {
        Self {
            primary,
            secondary: None,
            allow_local_to_cloud_failover: false,
        }
    }

    pub fn with_secondary(mut self, secondary: FailoverTarget) -> Self {
        self.secondary = Some(secondary);
        self
    }

    pub fn with_local_to_cloud_consent(mut self, allow: bool) -> Self {
        self.allow_local_to_cloud_failover = allow;
        self
    }

    /// Returns the secondary target if configured and allowed by the privacy boundary.
    pub fn permitted_secondary(&self) -> Result<Option<&FailoverTarget>, ModelError> {
        let Some(secondary) = self.secondary.as_ref() else {
            return Ok(None);
        };
        if self.primary.hosting == ProviderHosting::Local
            && secondary.hosting == ProviderHosting::Hosted
            && !self.allow_local_to_cloud_failover
        {
            return Err(ModelError::Unavailable(format!(
                "Refusing to fail over from local provider '{}' to hosted provider '{}' without explicit consent.",
                self.primary.name, secondary.name
            )));
        }
        Ok(Some(secondary))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ConsentFile {
    disclosed_providers: BTreeSet<String>,
}

/// Tracks which hosted providers the user has been notified about before
/// the very first screenshot is sent to them.
pub struct ScreenshotConsent {
    path: PathBuf,
    state: ConsentFile,
}

impl ScreenshotConsent {
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let state = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<ConsentFile>(&s).ok())
            .unwrap_or_default();
        Self { path, state }
    }

    pub fn default_path() -> Option<PathBuf> {
        crate::config::default_config_dir().map(|dir| dir.join("screenshot_consent.json"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns `Some(disclosure_message)` if this is the first screenshot going
    /// to a hosted provider that has not yet been acknowledged. Local providers
    /// always return `None`.
    pub fn disclosure_needed(&self, provider_name: &str, hosting: ProviderHosting) -> Option<String> {
        if hosting == ProviderHosting::Local {
            return None;
        }
        if self.state.disclosed_providers.contains(provider_name) {
            return None;
        }
        Some(format!(
            "First screenshot disclosure: Aries is about to send a screenshot to hosted provider '{provider_name}'. Continue?"
        ))
    }

    /// Records that the user has seen/accepted the screenshot disclosure for `provider_name`.
    pub fn acknowledge(&mut self, provider_name: &str) -> Result<(), ModelError> {
        self.state
            .disclosed_providers
            .insert(provider_name.to_owned());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| ModelError::Unavailable(format!("Cannot create consent dir: {e}")))?;
        }
        let body = serde_json::to_string_pretty(&self.state)
            .map_err(|e| ModelError::Unavailable(format!("Cannot serialize consent: {e}")))?;
        fs::write(&self.path, body)
            .map_err(|e| ModelError::Unavailable(format!("Cannot write consent file: {e}")))?;
        Ok(())
    }

    pub fn is_acknowledged(&self, provider_name: &str) -> bool {
        self.state.disclosed_providers.contains(provider_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_respects_retry_after_and_caps() {
        let policy = BackoffPolicy {
            max_retries: 3,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(2),
            ..Default::default()
        };
        assert_eq!(policy.delay_for(0, None), Duration::from_millis(100));
        assert_eq!(policy.delay_for(1, None), Duration::from_millis(200));
        assert_eq!(policy.delay_for(10, None), Duration::from_secs(2));
        assert_eq!(
            policy.delay_for(0, Some(Duration::from_secs(1))),
            Duration::from_secs(1)
        );
        assert_eq!(
            policy.delay_for(0, Some(Duration::from_secs(9))),
            Duration::from_secs(2)
        );
        assert_eq!(parse_retry_after("3"), Some(Duration::from_secs(3)));
    }

    #[test]
    fn local_to_cloud_failover_requires_consent() {
        let local = FailoverTarget {
            name: "ollama".into(),
            base_url: "http://127.0.0.1:11434".into(),
            model: "local".into(),
            hosting: ProviderHosting::Local,
        };
        let hosted = FailoverTarget {
            name: "gemini".into(),
            base_url: "https://generativelanguage.googleapis.com".into(),
            model: "gemini-3.8-flash".into(),
            hosting: ProviderHosting::Hosted,
        };

        let blocked = FailoverPolicy::new(local.clone()).with_secondary(hosted.clone());
        let err = blocked.permitted_secondary().unwrap_err();
        assert!(err.to_string().contains("without explicit consent"));

        let allowed = FailoverPolicy::new(local)
            .with_secondary(hosted.clone())
            .with_local_to_cloud_consent(true);
        assert_eq!(allowed.permitted_secondary().unwrap(), Some(&hosted));
    }

    #[test]
    fn screenshot_consent_prompts_once_for_hosted_and_never_for_local() {
        let dir = tempfile::tempdir().unwrap();
        let mut consent = ScreenshotConsent::load(dir.path().join("consent.json"));
        assert!(consent.disclosure_needed("ollama", ProviderHosting::Local).is_none());
        let msg = consent
            .disclosure_needed("gemini", ProviderHosting::Hosted)
            .expect("must disclose first screenshot");
        assert!(msg.contains("gemini"));

        consent.acknowledge("gemini").unwrap();
        let reloaded = ScreenshotConsent::load(dir.path().join("consent.json"));
        assert!(reloaded.disclosure_needed("gemini", ProviderHosting::Hosted).is_none());
    }
}
