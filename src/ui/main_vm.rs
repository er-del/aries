//! Real data loaders and screenshot tests for the Aries Main Window (Step 2).
//! Loads providers from `config/models.toml` and activity rows from JSONL action logs
//! (skipping damaged lines with a count notice). No network/Credential Manager on UI thread.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

use slint::{ModelRc, VecModel};

use crate::telemetry::{ActionLogRecord, ActionOutcome};

use super::{ActivityRow, DeciderRow, ProviderModelRow, ProviderRow};

/// Clear, consistent message shown in the mic/Home UI when no model is selected.
pub const NO_MODEL_SELECTED_MIC_MSG: &str =
    "No model selected. Open Models and choose a model before using the mic.";

/// Format the global active model pill label cleanly (never falls back to a fake provider).
pub fn active_model_badge_label(provider_name: &str, model_id: &str) -> String {
    let p = provider_name.trim();
    let m = model_id.trim();
    if p.is_empty() || m.is_empty() {
        "Active: None".to_string()
    } else {
        format!("Active: {p} · {m}")
    }
}

/// Resolve display metadata for the active `(provider_id, model_id)` selection.
/// Returns `("", "", "", false)` when either value is missing/empty (never defaults to ChatGPT or Gemini).
pub fn format_selected_provider_display(
    toml_text: &str,
    provider_id: Option<&str>,
    model_id: Option<&str>,
) -> (String, String, String, bool) {
    let Some(pid) = provider_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return (String::new(), String::new(), String::new(), false);
    };
    let Some(mid) = model_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return (String::new(), String::new(), String::new(), false);
    };
    let val = cached_models_toml(toml_text);
    let entry = val
        .as_ref()
        .and_then(|v| v.get("providers"))
        .and_then(|p| p.get(pid));
    let name = entry
        .and_then(|e| e.get("display_name"))
        .and_then(|v| v.as_str())
        .unwrap_or(pid)
        .to_string();
    let is_local = entry
        .and_then(|e| e.get("hosting"))
        .and_then(|v| v.as_str())
        .is_some_and(|h| h.eq_ignore_ascii_case("local"));
    (pid.to_string(), name, mid.to_string(), is_local)
}

/// Return a cached parsed `toml::Value` keyed by TOML content length and hash.
/// Avoids repeatedly re-parsing `config/models.toml` on clicks and refreshes.
pub fn cached_models_toml(toml_text: &str) -> Option<Arc<toml::Value>> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    toml_text.hash(&mut hasher);
    let key = (toml_text.len(), hasher.finish());

    type TomlCache = HashMap<(usize, u64), Arc<toml::Value>>;
    static CACHE: OnceLock<Mutex<TomlCache>> = OnceLock::new();
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = map.lock().ok().and_then(|g| g.get(&key).cloned()) {
        return Some(hit);
    }
    let parsed = Arc::new(toml::from_str::<toml::Value>(toml_text).ok()?);
    if let Ok(mut g) = map.lock() {
        if g.len() >= 8 {
            g.clear();
        }
        g.insert(key, parsed.clone());
    }
    Some(parsed)
}

/// Load helper / decision model provider rows directly from `config/models.toml` text.
pub fn load_decider_providers_from_toml(toml_text: &str, active_id: &str) -> Vec<DeciderRow> {
    let Some(val) = cached_models_toml(toml_text) else {
        return Vec::new();
    };
    let Some(table) = val.get("decision_providers").and_then(|v| v.as_table()) else {
        return Vec::new();
    };
    let mut rows = Vec::with_capacity(table.len());
    for (id, entry) in table {
        let name = entry
            .get("display_name")
            .and_then(|v| v.as_str())
            .unwrap_or(id.as_str());
        let adapter = entry
            .get("adapter")
            .and_then(|v| v.as_str())
            .unwrap_or("local");
        let base_url = entry.get("base_url").and_then(|v| v.as_str()).unwrap_or("");
        let default_model = entry
            .get("default_model")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let free_tier = entry
            .get("free_tier")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_local = entry
            .get("hosting")
            .and_then(|v| v.as_str())
            .is_some_and(|h| h.eq_ignore_ascii_case("local"));
        let note = entry
            .get("data_use_note")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        rows.push(DeciderRow {
            id: id.as_str().into(),
            name: name.into(),
            adapter: adapter.into(),
            base_url: base_url.into(),
            default_model: default_model.into(),
            free_tier,
            is_local,
            key_configured: false,
            note: note.into(),
            active: id == active_id,
        });
    }
    rows.sort_by_key(|r| match r.id.as_str() {
        "local" => 0,
        "gemini_decision" => 1,
        "jev" => 2,
        "openrouter_jev" => 3,
        "ollama" => 4,
        "openai_decisions" => 5,
        "custom" => 6,
        "disabled" => 7,
        _ => 8,
    });
    rows
}

/// Model option parsed from `config/models.toml` for a given provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderModelOption {
    pub id: String,
    pub recommended: bool,
    pub vision: bool,
    pub free: bool,
    pub note: String,
}

/// Load a provider's real model list from `config/models.toml`, flagging `default_model` as recommended.
pub fn load_provider_models_from_toml(
    toml_text: &str,
    provider_id: &str,
) -> Vec<ProviderModelOption> {
    let Some(val) = cached_models_toml(toml_text) else {
        return Vec::new();
    };
    let Some(entry) = val.get("providers").and_then(|p| p.get(provider_id)) else {
        return Vec::new();
    };
    let default_model = entry
        .get("default_model")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let Some(models) = entry.get("models").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(models.len());
    for m in models {
        let Some(id) = m.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let vision = m.get("vision").and_then(|v| v.as_bool()).unwrap_or(false);
        let free = m.get("free").and_then(|v| v.as_bool()).unwrap_or(false);
        let note = m
            .get("note")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let recommended = !default_model.is_empty() && id == default_model;
        out.push(ProviderModelOption {
            id: id.to_string(),
            recommended,
            vision,
            free,
            note,
        });
    }
    if !out.is_empty() && !out.iter().any(|o| o.recommended) {
        out[0].recommended = true;
    }
    out
}

/// Build consistently grouped provider rows with uniform auth metadata and per-model selection.
///
/// Guarantees:
/// - Uses official `chatgpt_siwc` (ChatGPT Plus/Pro via SIWC) and omits legacy `chatgpt` (`codex-oauth`).
/// - At most ONE `ProviderRow` has `active == true`, and ONLY when both `active_provider`
///   and `active_model` are non-empty.
/// - At most ONE `ProviderModelRow` across ALL providers has `selected == true`.
/// - Auth/connection status (`codex_signed_in`, `key_configured`) NEVER marks a provider as selected.
/// - If an active custom model ID is not in the static/live list (e.g. Ollama), appends it
///   with `selected: true` so the user can always see and deselect it.
pub fn build_unified_provider_rows(
    toml_text: &str,
    active_provider: Option<&str>,
    active_model: Option<&str>,
    key_configured: impl Fn(&str) -> bool,
    codex_signed_in: bool,
    codex_status: &str,
    siwc_models: &[(String, String)],
) -> Vec<ProviderRow> {
    let Some(val) = cached_models_toml(toml_text) else {
        return Vec::new();
    };
    let Some(table) = val.get("providers").and_then(|v| v.as_table()) else {
        return Vec::new();
    };

    let active_p = active_provider.map(str::trim).filter(|s| !s.is_empty());
    let active_m = active_model.map(str::trim).filter(|s| !s.is_empty());
    let (norm_active_p, norm_active_m) = match (active_p, active_m) {
        (Some(p), Some(m)) => (Some(p), Some(m)),
        _ => (None, None),
    };

    let mut rows = Vec::with_capacity(table.len());
    for (id, entry) in table {
        if id == "chatgpt" {
            continue;
        }
        let name = entry
            .get("display_name")
            .and_then(|v| v.as_str())
            .unwrap_or(id.as_str());
        let default_model = entry
            .get("default_model")
            .and_then(|v| v.as_str())
            .unwrap_or("—");
        let is_local = entry
            .get("hosting")
            .and_then(|v| v.as_str())
            .is_some_and(|h| h.eq_ignore_ascii_case("local"));
        let is_oauth = id == "chatgpt"
            || entry
                .get("adapter")
                .and_then(|v| v.as_str())
                .is_some_and(|a| a == "chatgpt-siwc");
        let auth_kind = if is_local {
            "local"
        } else if is_oauth {
            "oauth"
        } else {
            "api-key"
        };
        let group = if id == "gemini" || id == "gemini_live" {
            "recommended"
        } else if is_oauth {
            "oauth"
        } else if is_local {
            "local"
        } else {
            "other"
        };
        let key_name = if auth_kind == "api-key" {
            entry
                .get("credential_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
        } else {
            ""
        };
        let has_key = !key_name.is_empty() && key_configured(key_name);
        let auth_ready = match auth_kind {
            "local" => true,
            "oauth" => codex_signed_in,
            _ => has_key,
        };
        let auth_status = match auth_kind {
            "local" => "Local · No key".to_string(),
            "oauth" => {
                if codex_signed_in {
                    "Signed in".to_string()
                } else {
                    let lower = codex_status.trim().to_ascii_lowercase();
                    if lower.contains("not installed") {
                        "CLI missing".to_string()
                    } else if lower.contains("api key") {
                        "API key only".to_string()
                    } else if lower.contains("checking") {
                        "Checking…".to_string()
                    } else {
                        "Not signed in".to_string()
                    }
                }
            }
            _ => {
                if has_key {
                    "Key saved".to_string()
                } else {
                    "Key needed".to_string()
                }
            }
        };
        let has_vision = entry
            .get("models")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| {
                arr.iter()
                    .any(|m| m.get("vision").and_then(|b| b.as_bool()) == Some(true))
            })
            || (is_oauth && !siwc_models.is_empty());
        let data_note = entry
            .get("data_use_note")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let is_active_provider = norm_active_p == Some(id.as_str());
        let active_model_str = if is_active_provider {
            norm_active_m.unwrap_or("")
        } else {
            ""
        };

        let mut model_rows: Vec<ProviderModelRow> = if is_oauth && !siwc_models.is_empty() {
            let mut out: Vec<ProviderModelRow> = siwc_models
                .iter()
                .map(|(slug, display)| {
                    let s = slug.trim();
                    let d = if display.trim().is_empty() {
                        s
                    } else {
                        display.trim()
                    };
                    let selected = is_active_provider && norm_active_m == Some(s);
                    ProviderModelRow {
                        id: s.into(),
                        display_name: d.into(),
                        recommended: !default_model.is_empty() && s == default_model,
                        vision: true,
                        free: true,
                        note: "".into(),
                        selected,
                    }
                })
                .collect();
            if !out.is_empty() && !out.iter().any(|m| m.recommended) {
                out[0].recommended = true;
            }
            out
        } else {
            load_provider_models_from_toml(toml_text, id)
                .into_iter()
                .map(|opt| {
                    let selected = is_active_provider && norm_active_m == Some(opt.id.as_str());
                    ProviderModelRow {
                        id: opt.id.as_str().into(),
                        display_name: opt.id.as_str().into(),
                        recommended: opt.recommended,
                        vision: opt.vision,
                        free: opt.free,
                        note: opt.note.as_str().into(),
                        selected,
                    }
                })
                .collect()
        };

        if is_active_provider
            && let Some(active_mid) = norm_active_m
            && !model_rows.iter().any(|m| m.id.as_str() == active_mid)
        {
            model_rows.push(ProviderModelRow {
                id: active_mid.into(),
                display_name: active_mid.into(),
                recommended: false,
                vision: has_vision,
                free: is_local || is_oauth,
                note: if is_local {
                    "Active local model"
                } else {
                    "Active custom model"
                }
                .into(),
                selected: true,
            });
        }

        rows.push(ProviderRow {
            id: id.as_str().into(),
            name: name.into(),
            default_model: default_model.into(),
            group: group.into(),
            auth_kind: auth_kind.into(),
            auth_status: auth_status.into(),
            auth_ready,
            is_local,
            has_vision,
            key_configured: has_key,
            key_name: key_name.into(),
            data_note: data_note.into(),
            active: is_active_provider,
            active_model: active_model_str.into(),
            models: ModelRc::new(VecModel::from(model_rows)),
        });
    }

    rows.sort_by_key(|r| match r.id.as_str() {
        "gemini" => (0, r.name.to_string()),
        "gemini_live" => (1, r.name.to_string()),
        "chatgpt" => (2, r.name.to_string()),
        "ollama" => (3, r.name.to_string()),
        "lm_studio" => (4, r.name.to_string()),
        "openrouter" => (5, r.name.to_string()),
        "groq" => (6, r.name.to_string()),
        "nvidia_nim" => (7, r.name.to_string()),
        "cloudflare" => (8, r.name.to_string()),
        "openai" => (9, r.name.to_string()),
        "anthropic" => (10, r.name.to_string()),
        "deepseek" => (11, r.name.to_string()),
        _ => (12, r.name.to_string()),
    });
    rows
}

/// Backward-compatible loader wrapping [`build_unified_provider_rows`].
pub fn load_providers_from_toml(toml_text: &str, active_id: &str) -> Vec<ProviderRow> {
    let trimmed = active_id.trim();
    let default_model = if trimmed.is_empty() {
        None
    } else {
        cached_models_toml(toml_text)
            .and_then(|v| {
                v.get("providers")
                    .and_then(|p| p.get(trimmed))
                    .and_then(|e| e.get("default_model"))
                    .and_then(|m| m.as_str())
                    .map(str::to_string)
            })
            .filter(|m| !m.trim().is_empty() && m != "—")
    };
    let active_p = (!trimmed.is_empty()).then_some(trimmed);
    build_unified_provider_rows(
        toml_text,
        active_p,
        default_model.as_deref(),
        |_| false,
        false,
        "",
        &[],
    )
}

/// Parse an `action_log-*.jsonl` file safely, returning `(rows, skipped_damaged_lines)`.
pub fn parse_action_log_jsonl(content: &str, max_rows: usize) -> (Vec<ActivityRow>, usize) {
    let mut rows = Vec::new();
    let mut skipped = 0usize;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<ActionLogRecord>(trimmed) {
            Ok(rec) => {
                let secs = (rec.timestamp_ms / 1000) % 86_400;
                let h = secs / 3600;
                let m = (secs % 3600) / 60;
                let source = match rec.source {
                    crate::control::ActionSource::Operator => "me",
                    crate::control::ActionSource::Memory => "memory",
                    crate::control::ActionSource::Instant => "instant",
                    crate::control::ActionSource::Mcp => "MCP",
                    crate::control::ActionSource::Model => "model",
                };
                let model_calls = if matches!(
                    rec.source,
                    crate::control::ActionSource::Memory
                        | crate::control::ActionSource::Instant
                        | crate::control::ActionSource::Operator
                ) {
                    0
                } else {
                    1
                };
                let is_blocked = matches!(
                    rec.outcome,
                    ActionOutcome::Blocked | ActionOutcome::ModeBlocked | ActionOutcome::Failed
                );
                let outcome = match rec.outcome {
                    ActionOutcome::WaitingConfirmation => "Waiting",
                    ActionOutcome::Allowed => "Allowed",
                    ActionOutcome::Dispatched => "Sent",
                    ActionOutcome::Verified => "Verified",
                    ActionOutcome::AppliedUnverified => "Applied",
                    ActionOutcome::Blocked => "Blocked",
                    ActionOutcome::Cancelled => "Cancelled",
                    ActionOutcome::Failed => "Failed",
                    ActionOutcome::Stopped => "Stopped",
                    ActionOutcome::ModeChanged => "Mode changed",
                    ActionOutcome::ModeBlocked => "Escalation blocked",
                    ActionOutcome::Takeover => "Takeover",
                };
                let action_label = match rec.action_kind.as_str() {
                    "launch_app" => "Opened app",
                    "open_url" => "Opened link",
                    "key" => "Pressed key",
                    "text" => "Typed text",
                    "click" => "Clicked",
                    "desktopinput" => "Window action",
                    "permission_mode" => "Mode changed",
                    "stop" => "Stopped",
                    "blocked" => "Blocked",
                    other => other,
                };
                let target_clean = rec.target_summary.trim();
                let request_text = if target_clean.is_empty() {
                    action_label.to_string()
                } else {
                    format!("{action_label}: {target_clean}")
                };
                let result_text = match &rec.reason {
                    Some(r) if !r.trim().is_empty() => format!("{outcome} — {}", r.trim()),
                    _ => rec
                        .risk_category
                        .map(|c| format!("{outcome} ({c:?})"))
                        .unwrap_or_else(|| outcome.to_string()),
                };
                let is_zero_calls = model_calls == 0;
                rows.push(ActivityRow {
                    time: format!("{h:02}:{m:02}").into(),
                    request: request_text.into(),
                    source: source.into(),
                    model_calls,
                    outcome: result_text.into(),
                    latency_ms: 0,
                    is_blocked,
                    is_zero_calls,
                    day_group: "Today".into(),
                    see_ms: 0,
                    send_ms: 0,
                    think_ms: 0,
                    act_ms: 0,
                    app_ms: 0,
                    check_ms: 0,
                    waited_ms: 0,
                });
            }
            Err(_) => skipped += 1,
        }
    }
    if rows.len() > max_rows {
        rows.drain(0..rows.len() - max_rows);
    }
    rows.reverse();
    (rows, skipped)
}

/// Read the real action log file if it exists.
pub fn load_action_log_file(path: &Path, max_rows: usize) -> (Vec<ActivityRow>, usize) {
    let Ok(text) = fs::read_to_string(path) else {
        return (Vec::new(), 0);
    };
    parse_action_log_jsonl(&text, max_rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{MainTab, MainWindow, MemoryRow};
    use slint::{
        ComponentHandle, ModelRc, VecModel,
        platform::{
            Platform, PlatformError, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        },
    };
    use std::{cell::RefCell, path::PathBuf, rc::Rc};

    thread_local! {
        static MAIN_WIN: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
    }
    struct P(Rc<MinimalSoftwareWindow>);
    impl Platform for P {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }
    fn win() -> Rc<MinimalSoftwareWindow> {
        MAIN_WIN.with(|s| {
            if let Some(w) = s.borrow().as_ref() {
                return w.clone();
            }
            let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
            let _ = slint::platform::set_platform(Box::new(P(w.clone())));
            *s.borrow_mut() = Some(w.clone());
            w
        })
    }

    #[test]
    fn loads_real_models_toml_and_skips_damaged_jsonl_lines() {
        let toml_text = include_str!("../../config/models.toml");
        let providers = load_providers_from_toml(toml_text, "gemini");
        assert!(providers.len() >= 4);
        assert!(providers.iter().any(|p| p.id == "gemini" && p.active));

        let jsonl = concat!(
            "{bad json line\n",
            "{\"timestamp_ms\":3600000,\"session_id\":\"s1\",\"source\":\"memory\",\"permission_mode\":\"ask\",\"action_kind\":\"scroll\",\"target_summary\":\"Firefox\",\"outcome\":\"verified\",\"sensitive_redacted\":false}\n",
            "{\"timestamp_ms\":3660000,\"session_id\":\"s1\",\"source\":\"model\",\"permission_mode\":\"ask\",\"action_kind\":\"click\",\"target_summary\":\"Send\",\"risk_category\":\"sending\",\"outcome\":\"blocked\",\"sensitive_redacted\":false}\n",
        );
        let (rows, skipped) = parse_action_log_jsonl(jsonl, 50);
        assert_eq!(skipped, 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].model_calls, 0);
        assert!(rows[0].is_blocked);
    }

    #[test]
    fn render_main_window_screenshots() {
        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("docs")
            .join("screenshots")
            .join("main_window");
        let toml_text = include_str!("../../config/models.toml");
        let providers = load_providers_from_toml(toml_text, "gemini");

        let deciders = load_decider_providers_from_toml(toml_text, "local");
        assert!(deciders.iter().any(|d| d.id == "gemini_decision"));
        assert!(deciders.iter().any(|d| d.id == "jev"));
        assert!(deciders.iter().any(|d| d.id == "openrouter_jev"));
        assert!(deciders.iter().any(|d| d.id == "local" && d.active));

        let activity = vec![
            ActivityRow {
                time: "14:22".into(),
                request: "scroll · Firefox".into(),
                source: "memory".into(),
                model_calls: 0,
                outcome: "Verified (Normal)".into(),
                latency_ms: 42,
                is_blocked: false,
                is_zero_calls: true,
                day_group: "Today".into(),
                see_ms: 12,
                send_ms: 0,
                think_ms: 0,
                act_ms: 20,
                app_ms: 5,
                check_ms: 5,
                waited_ms: 0,
            },
            ActivityRow {
                time: "14:20".into(),
                request: "click · Send email".into(),
                source: "model".into(),
                model_calls: 1,
                outcome: "Blocked (Sending)".into(),
                latency_ms: 3180,
                is_blocked: true,
                is_zero_calls: false,
                day_group: "Today".into(),
                see_ms: 180,
                send_ms: 120,
                think_ms: 940,
                act_ms: 120,
                app_ms: 60,
                check_ms: 110,
                waited_ms: 1650,
            },
        ];
        let memory = vec![
            MemoryRow {
                id: "m1".into(),
                phrase: "scroll down in browser".into(),
                action_summary: "Direct wheel down on active tab".into(),
                verified: true,
                uses: 14,
                read_only: false,
            },
            MemoryRow {
                id: "m2".into(),
                phrase: "open export dialog".into(),
                action_summary: "Click Export button (edited)".into(),
                verified: false,
                uses: 3,
                read_only: false,
            },
        ];

        let w = win();
        for (slug, tab, sub_tab, dark, full, warn) in [
            ("home_dark", MainTab::Home, 0, true, false, false),
            ("history_dark", MainTab::History, 0, true, false, false),
            ("models_dark", MainTab::Models, 0, true, false, false),
            ("models_helper_dark", MainTab::Models, 1, true, false, false),
            ("models_keys_dark", MainTab::Models, 2, true, false, false),
            ("voice_dark", MainTab::Voice, 0, true, false, false),
            ("safety_full_dark", MainTab::Safety, 0, true, true, true),
            ("privacy_dark", MainTab::Privacy, 0, true, false, false),
        ] {
            let lw = 820u32;
            let lh = 580u32;
            w.set_size(slint::PhysicalSize::new(lw, lh));
            w.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.0,
            });
            let ui = MainWindow::new().unwrap();
            ui.set_active_tab(tab);
            ui.set_models_sub_tab(sub_tab);
            ui.set_dark_mode(dark);
            ui.set_full_mode_active(full);
            ui.set_show_full_warning(warn);
            ui.set_skipped_log_lines(1);
            ui.set_providers(ModelRc::new(VecModel::from(providers.clone())));
            ui.set_decider_providers(ModelRc::new(VecModel::from(deciders.clone())));
            ui.set_memory_rows(ModelRc::new(VecModel::from(memory.clone())));
            ui.set_activity_rows(ModelRc::new(VecModel::from(activity.clone())));
            ui.set_local_stt_models(ModelRc::new(VecModel::from(
                crate::ui::stt_models::LOCAL_STT_MODELS
                    .iter()
                    .map(|m| crate::ui::LocalSttRow {
                        id: m.id.into(),
                        name: m.name.into(),
                        size_label: m.size_label.into(),
                        note: m.note.into(),
                        recommended: m.recommended,
                        state_label: "Not downloaded".into(),
                        is_ready: false,
                        is_partial: false,
                        is_downloading: false,
                        progress_pct: 0,
                        active: false,
                    })
                    .collect::<Vec<_>>(),
            )));
            ui.show().unwrap();

            let mut pixels = vec![
                PremultipliedRgbaColor {
                    red: if dark { 0x14 } else { 0xe9 },
                    green: if dark { 0x14 } else { 0xec },
                    blue: if dark { 0x14 } else { 0xf0 },
                    alpha: 0xff,
                };
                (lw * lh) as usize
            ];
            w.request_redraw();
            w.draw_if_needed(|r| {
                r.render(&mut pixels, lw as usize);
            });
            let mut rgba = Vec::with_capacity((lw * lh * 4) as usize);
            for p in pixels {
                rgba.extend_from_slice(&[p.red, p.green, p.blue, 255]);
            }
            let path = out_dir.join(format!("{slug}.png"));
            fs::create_dir_all(&out_dir).unwrap();
            image::save_buffer(&path, &rgba, lw, lh, image::ColorType::Rgba8).unwrap();
            assert!(path.exists());
        }
    }

    #[test]
    fn cached_models_toml_returns_same_arc_pointer() {
        let toml_text = include_str!("../../config/models.toml");
        let a = cached_models_toml(toml_text).expect("parse models.toml");
        let b = cached_models_toml(toml_text).expect("cached models.toml");
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn unified_provider_rows_enforce_single_selection_and_consistent_grouping() {
        use slint::Model;

        let toml_text = include_str!("../../config/models.toml");

        // Signed into CodexOAuth + GEMINI_API_KEY configured, but NO model selected -> ZERO active!
        let none_rows = build_unified_provider_rows(
            toml_text,
            None,
            None,
            |cred| cred == "GEMINI_API_KEY",
            true,
            "Signed in",
            &[("gpt-6-luna".into(), "GPT-6 Luna".into())],
        );
        assert!(
            !none_rows.iter().any(|p| p.id == "chatgpt"),
            "legacy codex-oauth chatgpt must be omitted"
        );
        assert!(
            none_rows.iter().any(|p| p.id == "chatgpt_siwc"),
            "official chatgpt_siwc must be present"
        );
        assert_eq!(
            none_rows.iter().filter(|p| p.active).count(),
            0,
            "auth status must never mark a provider active"
        );
        let selected_count: usize = none_rows
            .iter()
            .map(|p| p.models.iter().filter(|m| m.selected).count())
            .sum();
        assert_eq!(selected_count, 0);

        // Every provider has consistent group, auth_kind, and auth_status metadata.
        for p in &none_rows {
            assert!(
                matches!(
                    p.group.as_str(),
                    "recommended" | "oauth" | "local" | "other"
                ),
                "unexpected group {} for {}",
                p.group,
                p.id
            );
            assert!(
                matches!(p.auth_kind.as_str(), "oauth" | "api-key" | "local"),
                "unexpected auth_kind {} for {}",
                p.auth_kind,
                p.id
            );
            assert!(
                !p.auth_status.is_empty(),
                "missing auth_status for {}",
                p.id
            );
        }

        // Select gemini_live / gemini-live-1 even while CodexOAuth is signed in -> ONLY gemini_live active.
        let gl_rows = build_unified_provider_rows(
            toml_text,
            Some("gemini_live"),
            Some("gemini-live-1"),
            |cred| cred == "GEMINI_API_KEY",
            true,
            "Signed in",
            &[("gpt-6-luna".into(), "GPT-6 Luna".into())],
        );
        let active_providers: Vec<_> = gl_rows.iter().filter(|p| p.active).collect();
        assert_eq!(active_providers.len(), 1);
        assert_eq!(active_providers[0].id.as_str(), "gemini_live");
        assert_eq!(active_providers[0].active_model.as_str(), "gemini-live-1");
        let chatgpt = gl_rows.iter().find(|p| p.id == "chatgpt_siwc").unwrap();
        assert!(
            !chatgpt.active,
            "chatgpt_siwc must not stay selected when gemini_live is active"
        );
        assert_eq!(chatgpt.active_model.as_str(), "");
        assert!(chatgpt.models.iter().all(|m| !m.selected));
        assert!(
            chatgpt.auth_ready,
            "signed-in status remains visible independently of selection"
        );

        // Custom local model on Ollama is appended and marked selected so user can deselect it.
        let ollama_rows = build_unified_provider_rows(
            toml_text,
            Some("ollama"),
            Some("llama3.2:latest"),
            |_| false,
            true,
            "Signed in",
            &[],
        );
        assert_eq!(ollama_rows.iter().filter(|p| p.active).count(), 1);
        let ollama = ollama_rows.iter().find(|p| p.id == "ollama").unwrap();
        assert!(ollama.active);
        assert!(
            ollama
                .models
                .iter()
                .any(|m| m.id == "llama3.2:latest" && m.selected)
        );
        assert!(
            ollama_rows
                .iter()
                .filter(|p| p.id != "ollama")
                .all(|p| !p.active && p.models.iter().all(|m| !m.selected))
        );
    }

    #[test]
    fn active_model_badge_and_display_never_fabricate_default_provider() {
        let toml_text = include_str!("../../config/models.toml");
        assert_eq!(active_model_badge_label("", ""), "Active: None");
        assert_eq!(
            active_model_badge_label("Google Gemini", "gemini-3.5-flash-lite"),
            "Active: Google Gemini · gemini-3.5-flash-lite"
        );
        assert_eq!(
            format_selected_provider_display(toml_text, None, Some("gpt-6-luna")),
            (String::new(), String::new(), String::new(), false)
        );
        assert_eq!(
            format_selected_provider_display(toml_text, Some("gemini"), None),
            (String::new(), String::new(), String::new(), false)
        );
        assert_eq!(
            format_selected_provider_display(toml_text, Some("ollama"), Some("llama3.2")),
            (
                "ollama".into(),
                "Ollama (local)".into(),
                "llama3.2".into(),
                true
            )
        );
    }

    #[test]
    fn main_window_defaults_to_no_model_selected_and_decouples_oauth_status() {
        let _w = win();
        let ui = MainWindow::new().unwrap();
        assert_eq!(ui.get_active_provider_id().as_str(), "");
        assert_eq!(ui.get_active_provider().as_str(), "");
        assert_eq!(ui.get_active_model().as_str(), "");
        assert_eq!(ui.get_quota_provider_label().as_str(), "No model selected");
        assert_eq!(ui.get_mic_error_message().as_str(), "");
        assert_eq!(ui.get_key_target_provider_id().as_str(), "");

        // Even with siwc_connected=true and a model list populated, zero providers are active
        // until the user explicitly selects one.
        let toml_text = include_str!("../../config/models.toml");
        let rows = build_unified_provider_rows(
            toml_text,
            None,
            None,
            |cred| cred == "GEMINI_API_KEY",
            true,
            "Signed in",
            &[("gpt-6-luna".into(), "GPT-6 Luna".into())],
        );
        ui.set_siwc_connected(true);
        ui.set_use_chatgpt_plan(false);
        ui.set_providers(ModelRc::new(VecModel::from(rows)));
        assert_eq!(ui.get_active_provider_id().as_str(), "");
        assert_eq!(ui.get_active_model().as_str(), "");
        ui.set_mic_error_message(NO_MODEL_SELECTED_MIC_MSG.into());
        assert_eq!(
            ui.get_mic_error_message().as_str(),
            NO_MODEL_SELECTED_MIC_MSG
        );
    }
}
