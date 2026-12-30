//! Real data loaders and screenshot tests for the Aries Main Window (Step 2).
//! Loads providers from `config/models.toml` and activity rows from JSONL action logs
//! (skipping damaged lines with a count notice). No network/Credential Manager on UI thread.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

use crate::telemetry::{ActionLogRecord, ActionOutcome};

use super::{ActivityRow, DeciderRow, ProviderRow};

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
        let base_url = entry
            .get("base_url")
            .and_then(|v| v.as_str())
            .unwrap_or("");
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

/// Load provider rows directly from `config/models.toml` text.
pub fn load_providers_from_toml(toml_text: &str, active_id: &str) -> Vec<ProviderRow> {
    let Some(val) = cached_models_toml(toml_text) else {
        return Vec::new();
    };
    let Some(table) = val.get("providers").and_then(|v| v.as_table()) else {
        return Vec::new();
    };
    let mut rows = Vec::with_capacity(table.len());
    for (id, entry) in table {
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
        let has_vision = entry
            .get("models")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| {
                arr.iter()
                    .any(|m| m.get("vision").and_then(|b| b.as_bool()) == Some(true))
            });
        let data_note = entry
            .get("data_use_note")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        rows.push(ProviderRow {
            id: id.as_str().into(),
            name: name.into(),
            default_model: default_model.into(),
            is_local,
            has_vision,
            key_configured: false,
            data_note: data_note.into(),
            active: id == active_id,
        });
    }
    rows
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
                let decision = rec
                    .risk_category
                    .map(|c| format!("{c:?}"))
                    .unwrap_or_else(|| "Normal".into());
                let is_zero_calls = model_calls == 0;
                rows.push(ActivityRow {
                    time: format!("{h:02}:{m:02}").into(),
                    request: format!("{} · {}", rec.action_kind, rec.target_summary).into(),
                    source: source.into(),
                    model_calls,
                    outcome: format!("{outcome} ({decision})").into(),
                    latency_ms: 0,
                    is_blocked,
                    is_zero_calls,
                    day_group: "Today".into(),
                    see_ms: 1,
                    send_ms: 0,
                    think_ms: if is_zero_calls { 0 } else { 1 },
                    act_ms: 1,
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
}

