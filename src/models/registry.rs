//! Data-driven provider and model registry loaded from `config/models.toml`.

use std::{collections::BTreeMap, fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::models::ModelError;

const EMBEDDED_MODELS_TOML: &str = include_str!("../../config/models.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderHosting {
    Local,
    Hosted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub rpm_free: Option<u32>,
    #[serde(default)]
    pub rpd_free: Option<u32>,
    #[serde(default)]
    pub tpm_free: Option<u64>,
    #[serde(default)]
    pub free: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderEntry {
    pub display_name: String,
    pub adapter: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub credential_name: Option<String>,
    pub hosting: ProviderHosting,
    #[serde(default)]
    pub free_tier: bool,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub fallback_models: Vec<String>,
    #[serde(default)]
    pub data_use_note: Option<String>,
    #[serde(default)]
    pub docs_url: Option<String>,
    #[serde(default)]
    pub docs_verified: Option<String>,
    #[serde(default)]
    pub models: Vec<ModelEntry>,
}

impl ProviderEntry {
    pub fn is_local(&self) -> bool {
        self.hosting == ProviderHosting::Local
    }

    pub fn supports_vision(&self, model_id: &str) -> bool {
        self.models
            .iter()
            .find(|m| m.id == model_id)
            .is_some_and(|m| m.vision)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingProfiles {
    #[serde(default)]
    pub planner_provider: Option<String>,
    #[serde(default)]
    pub planner_model: Option<String>,
    #[serde(default)]
    pub fast_provider: Option<String>,
    #[serde(default)]
    pub fast_model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRegistry {
    pub schema_version: u32,
    #[serde(default)]
    pub routing: Option<RoutingProfiles>,
    pub providers: BTreeMap<String, ProviderEntry>,
}

impl ModelRegistry {
    pub fn from_toml_str(source: &str) -> Result<Self, ModelError> {
        let registry: Self = toml::from_str(source)
            .map_err(|e| ModelError::Config(format!("Invalid models registry TOML: {e}")))?;
        if registry.schema_version != 1 {
            return Err(ModelError::Config(format!(
                "Unsupported models registry schema_version {}",
                registry.schema_version
            )));
        }
        Ok(registry)
    }

    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, ModelError> {
        let text = fs::read_to_string(path.as_ref()).map_err(|e| {
            ModelError::Config(format!("Cannot read models registry ({})", e.kind()))
        })?;
        Self::from_toml_str(&text)
    }

    /// Loads `config/models.toml` from disk if present next to the cwd/exe,
    /// falling back to the embedded copy compiled into the binary.
    pub fn load_default() -> Result<Self, ModelError> {
        let cwd_path = Path::new("config/models.toml");
        if cwd_path.is_file() {
            return Self::from_file(cwd_path);
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let beside_exe = dir.join("config/models.toml");
            if beside_exe.is_file() {
                return Self::from_file(beside_exe);
            }
        }
        Self::from_toml_str(EMBEDDED_MODELS_TOML)
    }

    pub fn provider(&self, id: &str) -> Option<&ProviderEntry> {
        self.providers.get(id)
    }

    pub fn is_local(&self, id: &str) -> Option<bool> {
        self.providers.get(id).map(ProviderEntry::is_local)
    }

    pub fn model_supports_vision(&self, provider_id: &str, model_id: &str) -> bool {
        self.providers
            .get(provider_id)
            .is_some_and(|p| p.supports_vision(model_id))
    }

    /// Optional stronger model profile for multi-step planning turns.
    pub fn planner_profile(&self) -> Option<(&str, &str)> {
        let routing = self.routing.as_ref()?;
        Some((
            routing.planner_provider.as_deref()?,
            routing.planner_model.as_deref()?,
        ))
    }

    /// Optional fast model profile for simple follow-up turns.
    pub fn fast_profile(&self) -> Option<(&str, &str)> {
        let routing = self.routing.as_ref()?;
        Some((
            routing.fast_provider.as_deref()?,
            routing.fast_model.as_deref()?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_registry_parses_and_has_expected_flags() {
        let reg = ModelRegistry::from_toml_str(EMBEDDED_MODELS_TOML).unwrap();
        assert_eq!(reg.schema_version, 1);

        let gemini = reg.provider("gemini").expect("gemini");
        assert!(!gemini.is_local());
        assert!(gemini.free_tier);
        assert!(gemini.supports_vision("gemini-3.8-flash"));

        let gemini_live = reg.provider("gemini_live").expect("gemini_live");
        assert!(!gemini_live.is_local());
        assert!(gemini_live.free_tier);
        assert_eq!(gemini_live.adapter, "gemini-live");
        assert_eq!(gemini_live.default_model.as_deref(), Some("gemini-live-1"));
        assert!(gemini_live.fallback_models.is_empty());
        assert!(gemini_live.supports_vision("gemini-live-1"));

        let groq = reg.provider("groq").expect("groq");
        assert!(groq.supports_vision("qwen/qwen3.8-27b"));
        assert!(!groq.supports_vision("llama-3.1-8b-instant"));

        let ollama = reg.provider("ollama").expect("ollama");
        assert!(ollama.is_local());

        let lm_studio = reg.provider("lm_studio").expect("lm_studio");
        assert!(lm_studio.is_local());

        let deepseek = reg.provider("deepseek").expect("deepseek");
        assert!(deepseek.supports_vision("deepseek-flash"));
        assert!(!deepseek.supports_vision("deepseek-v4-pro"));

        assert_eq!(reg.planner_profile(), Some(("gemini", "gemini-3.5-flash")));
        assert_eq!(
            reg.fast_profile(),
            Some(("gemini", "gemini-3.5-flash-lite"))
        );
    }
}
