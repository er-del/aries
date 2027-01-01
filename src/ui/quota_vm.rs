//! Per-provider daily usage & quota snapshot built from real local telemetry
//! (`telemetry/usage-YYYY-MM-DD.jsonl`) and rate limits in `config/models.toml`.
//! Never fabricates limits for providers without published caps.

use std::{fs, path::Path};

use crate::{
    telemetry::{UsageRecord, format_cost},
    ui::main_vm::cached_models_toml,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderQuotaLimit {
    pub rpm: Option<u64>,
    pub rpd: Option<u64>,
    pub tpm: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderQuotaSnapshot {
    pub provider_id: String,
    pub provider_label: String,
    pub model_id: String,
    pub requests_today: u64,
    pub input_tokens_today: u64,
    pub cached_tokens_today: u64,
    pub output_tokens_today: u64,
    pub images_today: u64,
    pub cost_label: String,
    pub rpd_limit: Option<u64>,
    pub rpm_limit: Option<u64>,
    pub tpm_limit: Option<u64>,
    pub rpd_fraction: f32,
    pub cache_hit_pct: u32,
    pub status_note: String,
    pub has_external_usage_url: bool,
}

impl ProviderQuotaSnapshot {
    pub fn tokens_label(&self) -> String {
        format!(
            "{} in · {} out ({}% cached)",
            fmt_count(self.input_tokens_today),
            fmt_count(self.output_tokens_today),
            self.cache_hit_pct
        )
    }

    pub fn requests_label(&self) -> String {
        match self.rpd_limit {
            Some(limit) if limit > 0 => format!("{} / {} req today", self.requests_today, limit),
            _ => format!("{} req today", self.requests_today),
        }
    }

    pub fn limits_label(&self) -> String {
        let mut parts = Vec::new();
        if let Some(rpm) = self.rpm_limit {
            parts.push(format!("{rpm} RPM"));
        }
        if let Some(rpd) = self.rpd_limit {
            parts.push(format!("{rpd} RPD"));
        }
        if let Some(tpm) = self.tpm_limit {
            parts.push(format!("{} TPM", fmt_count(tpm)));
        }
        if parts.is_empty() {
            "No local cap configured".into()
        } else {
            parts.join(" · ")
        }
    }
}

fn fmt_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Extract optional published free-tier rate limits (`rpm_free`, `rpd_free`, `tpm_free`)
/// for `(provider_id, model_id)` from `config/models.toml`.
pub fn parse_model_limits(
    toml_text: &str,
    provider_id: &str,
    model_id: &str,
) -> (String, ProviderQuotaLimit) {
    let Some(val) = cached_models_toml(toml_text) else {
        return (provider_id.to_string(), ProviderQuotaLimit::default());
    };
    let Some(entry) = val.get("providers").and_then(|p| p.get(provider_id)) else {
        return (provider_id.to_string(), ProviderQuotaLimit::default());
    };
    let label = entry
        .get("display_name")
        .and_then(|v| v.as_str())
        .unwrap_or(provider_id)
        .to_string();
    let mut lim = ProviderQuotaLimit::default();
    if let Some(models) = entry.get("models").and_then(|v| v.as_array()) {
        let picked = models
            .iter()
            .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(model_id))
            .or_else(|| models.first());
        if let Some(m) = picked {
            lim.rpm = m
                .get("rpm_free")
                .and_then(|v| v.as_integer())
                .and_then(|n| u64::try_from(n).ok());
            lim.rpd = m
                .get("rpd_free")
                .and_then(|v| v.as_integer())
                .and_then(|n| u64::try_from(n).ok());
            lim.tpm = m
                .get("tpm_free")
                .and_then(|v| v.as_integer())
                .and_then(|n| u64::try_from(n).ok());
        }
    }
    (label, lim)
}

fn provider_matches(record_provider: &str, active_provider: &str) -> bool {
    let r = record_provider.trim().to_ascii_lowercase();
    let a = active_provider.trim().to_ascii_lowercase();
    if r == a {
        return true;
    }
    // `gemini-live` logs under `"gemini"` in usage JSONL.
    if (a == "gemini_live" || a == "gemini")
        && (r == "gemini" || r == "gemini_live" || r == "gemini-live")
    {
        return true;
    }
    if (a == "chatgpt_siwc" || a == "chatgpt")
        && (r == "chatgpt_siwc" || r == "chatgpt" || r == "openai_siwc")
    {
        return true;
    }
    false
}

/// Find today's newest `usage-*.jsonl` file under `<data_dir>/telemetry`.
pub fn find_latest_usage_log(data_dir: &Path) -> Option<std::path::PathBuf> {
    let dir = data_dir.join("telemetry");
    let entries = fs::read_dir(dir).ok()?;
    let mut files: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("usage-") && n.ends_with(".jsonl"))
        })
        .collect();
    files.sort();
    files.pop()
}

/// Aggregate raw JSONL usage text for `(provider_id, model_id)` safely, skipping damaged lines.
pub fn aggregate_provider_quota(
    jsonl_content: &str,
    toml_text: &str,
    provider_id: &str,
    model_id: &str,
) -> ProviderQuotaSnapshot {
    let (provider_label, lim) = parse_model_limits(toml_text, provider_id, model_id);
    let mut reqs = 0u64;
    let mut input = 0u64;
    let mut cached = 0u64;
    let mut output = 0u64;
    let mut images = 0u64;
    let mut known_micro_usd = 0u64;
    let mut has_unknown = false;
    let mut skipped = 0u64;

    for line in jsonl_content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(rec) = serde_json::from_str::<UsageRecord>(trimmed) else {
            skipped += 1;
            continue;
        };
        if !provider_matches(&rec.provider, provider_id) {
            continue;
        }
        // When both are Gemini, narrow by model when looking specifically at Live vs HTTP.
        if provider_id == "gemini_live" && !rec.model.to_ascii_lowercase().contains("live") {
            continue;
        }
        reqs = reqs.saturating_add(1);
        input = input.saturating_add(rec.input_tokens);
        cached = cached.saturating_add(rec.cached_tokens);
        output = output.saturating_add(rec.output_tokens);
        images = images.saturating_add(rec.images_sent);
        match rec.micro_usd {
            Some(c) => known_micro_usd = known_micro_usd.saturating_add(c),
            None => has_unknown = true,
        }
    }

    let rpd_fraction = match lim.rpd {
        Some(limit) if limit > 0 => (reqs as f32 / limit as f32).clamp(0.0, 1.0),
        _ => 0.0,
    };
    let cache_hit_pct = if input > 0 {
        ((cached.min(input) as f64 / input as f64) * 100.0).round() as u32
    } else {
        0
    };
    let is_chatgpt = provider_id == "chatgpt_siwc" || provider_id == "chatgpt";
    let cost_label = if is_chatgpt {
        "Included in ChatGPT plan".into()
    } else if reqs == 0 {
        "$0.00 today".into()
    } else if known_micro_usd > 0 && has_unknown {
        format!("{} today", format_cost(known_micro_usd, true))
    } else if has_unknown {
        "Plan / unpriced".into()
    } else {
        format!("{} today", format_cost(known_micro_usd, false))
    };

    let status_note = if is_chatgpt {
        "Account quota is enforced by OpenAI — use Open usage for live remaining balance.".into()
    } else if lim.rpd.is_some() {
        let pct = (rpd_fraction * 100.0).round() as u32;
        if pct >= 90 {
            format!("Near daily free-tier cap ({pct}% used).")
        } else if skipped > 0 {
            format!("{pct}% of local daily free-tier cap ({skipped} damaged line(s) skipped).")
        } else {
            format!("{pct}% of daily free-tier cap used locally.")
        }
    } else if skipped > 0 {
        format!("Local count only ({skipped} damaged line(s) skipped).")
    } else {
        "Tracked locally from telemetry/usage-*.jsonl.".into()
    };

    ProviderQuotaSnapshot {
        provider_id: provider_id.to_string(),
        provider_label,
        model_id: model_id.to_string(),
        requests_today: reqs,
        input_tokens_today: input,
        cached_tokens_today: cached,
        output_tokens_today: output,
        images_today: images,
        cost_label,
        rpd_limit: lim.rpd,
        rpm_limit: lim.rpm,
        tpm_limit: lim.tpm,
        rpd_fraction,
        cache_hit_pct,
        status_note,
        has_external_usage_url: is_chatgpt,
    }
}

/// Read the latest local usage log file for `(provider_id, model_id)`.
pub fn load_provider_quota_from_dir(
    data_dir: &Path,
    toml_text: &str,
    provider_id: &str,
    model_id: &str,
) -> ProviderQuotaSnapshot {
    let raw = find_latest_usage_log(data_dir)
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default();
    aggregate_provider_quota(&raw, toml_text, provider_id, model_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_usage_skips_damaged_lines_and_caps_ratio() {
        let toml = include_str!("../../config/models.toml");
        let log = concat!(
            "{\"timestamp_ms\":1,\"role\":\"brain\",\"provider\":\"gemini\",\"model\":\"gemini-live-1\",\"input_tokens\":1000,\"cached_tokens\":600,\"output_tokens\":100,\"images_sent\":2,\"micro_usd\":5000}\n",
            "not valid json {{\n",
            "{\"timestamp_ms\":2,\"role\":\"brain\",\"provider\":\"gemini\",\"model\":\"gemini-3.5-flash\",\"input_tokens\":9999,\"cached_tokens\":0,\"output_tokens\":50,\"images_sent\":1,\"micro_usd\":1000}\n",
            "{\"timestamp_ms\":3,\"role\":\"brain\",\"provider\":\"gemini\",\"model\":\"gemini-live-1\",\"input_tokens\":1000,\"cached_tokens\":400,\"output_tokens\":100,\"images_sent\":1,\"micro_usd\":3000}\n",
        );
        let snap = aggregate_provider_quota(log, toml, "gemini_live", "gemini-live-1");
        assert_eq!(snap.requests_today, 2);
        assert_eq!(snap.input_tokens_today, 2000);
        assert_eq!(snap.cached_tokens_today, 1000);
        assert_eq!(snap.cache_hit_pct, 50);
        assert_eq!(snap.output_tokens_today, 200);
        assert_eq!(snap.images_today, 3);
        assert_eq!(snap.rpd_limit, Some(20));
        assert!((snap.rpd_fraction - 0.1).abs() < 0.001);
        assert!(snap.status_note.contains("1 damaged"));
        assert!(!snap.has_external_usage_url);
    }

    #[test]
    fn chatgpt_and_empty_logs_stay_honest() {
        let toml = include_str!("../../config/models.toml");
        let chatgpt = aggregate_provider_quota("", toml, "chatgpt_siwc", "gpt-6-luna");
        assert_eq!(chatgpt.requests_today, 0);
        assert_eq!(chatgpt.cache_hit_pct, 0);
        assert!(chatgpt.has_external_usage_url);
        assert!(chatgpt.cost_label.contains("ChatGPT"));

        let custom = aggregate_provider_quota("", toml, "custom_local", "llama3");
        assert_eq!(custom.rpd_limit, None);
        assert_eq!(custom.limits_label(), "No local cap configured");
    }
}
