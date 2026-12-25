//! Real data loaders and screenshot tests for the Aries Main Window (Step 2).
//! Loads providers from `config/models.toml` and activity rows from JSONL action logs
//! (skipping damaged lines with a count notice). No network/Credential Manager on UI thread.

use std::{fs, path::Path};

use crate::telemetry::{ActionLogRecord, ActionOutcome};

use super::{ActivityRow, ProviderRow};

/// Load provider rows directly from `config/models.toml` text.
pub fn load_providers_from_toml(toml_text: &str, active_id: &str) -> Vec<ProviderRow> {
    let Ok(val) = toml::from_str::<toml::Value>(toml_text) else {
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
                rows.push(ActivityRow {
                    time: format!("{h:02}:{m:02}").into(),
                    source: source.into(),
                    action: format!("{} · {}", rec.action_kind, rec.target_summary).into(),
                    decision: decision.into(),
                    outcome: outcome.into(),
                    model_calls,
                    is_blocked,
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
        let mut providers = load_providers_from_toml(toml_text, "gemini");
        providers.truncate(4);

        let activity = vec![
            ActivityRow {
                time: "14:22".into(),
                source: "memory".into(),
                action: "scroll · Firefox".into(),
                decision: "Normal".into(),
                outcome: "Verified".into(),
                model_calls: 0,
                is_blocked: false,
            },
            ActivityRow {
                time: "14:20".into(),
                source: "model".into(),
                action: "click · Send email".into(),
                decision: "Sending".into(),
                outcome: "Blocked".into(),
                model_calls: 1,
                is_blocked: true,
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
        for (slug, tab, dark, full, warn) in [
            ("home_light", MainTab::Home, false, false, false),
            ("models_light", MainTab::Models, false, false, false),
            ("memory_dark", MainTab::Memory, true, false, false),
            ("activity_light", MainTab::Activity, false, false, false),
            ("settings_full_dark", MainTab::Settings, true, true, true),
        ] {
            let lw = 940u32;
            let lh = 620u32;
            w.set_size(slint::PhysicalSize::new(lw, lh));
            w.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.0,
            });
            let ui = MainWindow::new().unwrap();
            ui.set_active_tab(tab);
            ui.set_dark_mode(dark);
            ui.set_full_mode_active(full);
            ui.set_show_full_warning(warn);
            ui.set_skipped_log_lines(1);
            ui.set_providers(ModelRc::new(VecModel::from(providers.clone())));
            ui.set_memory_rows(ModelRc::new(VecModel::from(memory.clone())));
            ui.set_activity_rows(ModelRc::new(VecModel::from(activity.clone())));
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
}

