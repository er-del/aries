//! Append-only per-request timing and memory-tier trace log.
//!
//! Writes `request_trace-YYYY-MM-DD.jsonl` under `%LOCALAPPDATA%\Aries\telemetry`.
//! Strictly NEVER records typed text, passwords, or screen content.

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::action_log::{now_unix_ms, redact_secrets};
use crate::private_fs;

const DAY_MS: u64 = 86_400_000;

/// One structured timing record for a single request.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestTraceRecord {
    pub timestamp_ms: u64,
    pub session_id: String,
    pub request_kind: String,
    /// `"instant" | "uia_selector" | "relative_pos" | "model" | "none"`
    pub memory_tier: String,
    pub resolve_ms: u64,
    pub uia_search_ms: u64,
    pub screenshot_ms: u64,
    pub model_call_ms: u64,
    pub action_ms: u64,
    pub verify_ms: u64,
    pub total_ms: u64,
    pub retries: u32,
    /// True when a UIA search hit its timeout limit (e.g. 250 ms) and fell back.
    #[serde(default)]
    pub uia_timeout_fallback: bool,
    /// `"ok" | "failed" | "timeout" | "blocked" | "unresolved"`
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RequestTraceRecord {
    pub fn sanitize_error(err: &str) -> String {
        let scrubbed = redact_secrets(err);
        scrubbed.chars().take(180).collect()
    }
}

pub fn default_telemetry_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("Aries").join("telemetry"))
}

fn trace_path(dir: &Path, timestamp_ms: u64) -> PathBuf {
    let day = timestamp_ms / DAY_MS;
    let (year, month, dom) = crate::utc::civil_date(day);
    dir.join(format!("request_trace-{year:04}-{month:02}-{dom:02}.jsonl"))
}

/// Append a trace record to `<dir>/request_trace-YYYY-MM-DD.jsonl`. Best-effort.
pub fn append_trace_to(dir: &Path, record: &RequestTraceRecord) {
    if !dir.is_absolute() {
        return;
    }
    if private_fs::create_private_dir(dir).is_err() {
        return;
    }
    let path = trace_path(dir, record.timestamp_ms);
    let Ok(line) = serde_json::to_string(record) else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

/// Append a trace record to the default `%LOCALAPPDATA%\Aries\telemetry` directory.
pub fn append_trace(mut record: RequestTraceRecord) {
    if record.timestamp_ms == 0 {
        record.timestamp_ms = now_unix_ms();
    }
    if let Some(err) = record.error.as_deref() {
        record.error = Some(RequestTraceRecord::sanitize_error(err));
    }
    if let Some(dir) = default_telemetry_dir() {
        append_trace_to(&dir, &record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_jsonl_and_redacts_secrets() {
        let tmp = std::env::temp_dir().join(format!("aries-trace-test-{}", uuid::Uuid::new_v4()));
        let rec = RequestTraceRecord {
            timestamp_ms: 1_700_000_000_000,
            session_id: "sess-1".into(),
            request_kind: "resolve".into(),
            memory_tier: "model".into(),
            resolve_ms: 251,
            uia_search_ms: 250,
            screenshot_ms: 18,
            model_call_ms: 640,
            action_ms: 35,
            verify_ms: 12,
            total_ms: 956,
            retries: 0,
            uia_timeout_fallback: true,
            outcome: "ok".into(),
            error: Some(RequestTraceRecord::sanitize_error(
                "token sk-secret12345 failed",
            )),
        };
        append_trace_to(&tmp, &rec);
        let path = trace_path(&tmp, rec.timestamp_ms);
        let body = std::fs::read_to_string(&path).expect("trace file should exist");
        assert!(!body.contains("sk-secret12345"));
        assert!(body.contains("\"uia_timeout_fallback\":true"));
        assert!(body.contains("\"uia_search_ms\":250"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
