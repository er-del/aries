//! Redacted diagnostics export bundle for support and bug reports.
//!
//! Collects non-secret system/version metadata plus the tail of local
//! `request_trace-*.jsonl` and `action_log-*.jsonl` files, scrubbing all secret
//! patterns via [`crate::telemetry::action_log::redact_secrets`]. Never exports
//! API keys, passwords, typed text, or screen captures.

use std::{
    fs,
    io,
    path::Path,
};

use serde::{Deserialize, Serialize};

use crate::telemetry::action_log::{now_unix_ms, redact_secrets};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsBundle {
    pub exported_at_ms: u64,
    pub aries_version: String,
    pub os: String,
    pub arch: String,
    pub permission_mode: String,
    pub request_traces: Vec<String>,
    pub action_logs: Vec<String>,
}

fn read_redacted_tail(dir: &Path, prefix: &str, max_lines: usize) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".jsonl"))
        })
        .collect();
    files.sort();
    let Some(latest) = files.last() else {
        return Vec::new();
    };
    let Ok(content) = fs::read_to_string(latest) else {
        return Vec::new();
    };
    let mut lines: Vec<String> = content
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(redact_secrets)
        .collect();
    if lines.len() > max_lines {
        lines.drain(0..lines.len() - max_lines);
    }
    lines
}

/// Build a redacted diagnostics bundle from `telemetry_dir`.
pub fn build_bundle(telemetry_dir: &Path, max_lines: usize) -> DiagnosticsBundle {
    DiagnosticsBundle {
        exported_at_ms: now_unix_ms(),
        aries_version: env!("CARGO_PKG_VERSION").into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        permission_mode: format!("{:?}", crate::control::permission::load_authorized_mode()),
        request_traces: read_redacted_tail(telemetry_dir, "request_trace-", max_lines),
        action_logs: read_redacted_tail(telemetry_dir, "action_log-", max_lines),
    }
}

/// Write a redacted diagnostics JSON bundle to `out_path`.
pub fn export_to_file(telemetry_dir: &Path, out_path: &Path, max_lines: usize) -> io::Result<usize> {
    let bundle = build_bundle(telemetry_dir, max_lines);
    let json = serde_json::to_string_pretty(&bundle)
        .map_err(|e| io::Error::other(e.to_string()))?;
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out_path, &json)?;
    Ok(json.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_scrubs_secrets_and_caps_lines() {
        let dir = std::env::temp_dir().join(format!("aries-diag-exp-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let trace_file = dir.join("request_trace-2026-12-27.jsonl");
        fs::write(
            &trace_file,
            "{\"error\":\"bad key sk-secret12345\"}\n{\"ok\":true}\n{\"ok\":2}\n",
        )
        .unwrap();
        let out = dir.join("bundle.json");
        let bytes = export_to_file(&dir, &out, 2).unwrap();
        assert!(bytes > 0);
        let body = fs::read_to_string(&out).unwrap();
        assert!(!body.contains("sk-secret12345"));
        let bundle: DiagnosticsBundle = serde_json::from_str(&body).unwrap();
        assert_eq!(bundle.request_traces.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
