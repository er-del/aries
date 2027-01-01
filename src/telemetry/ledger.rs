use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

use super::{
    TelemetryEvent, TelemetrySink,
    history::{HistoryRecord, HistorySteps},
    usage::{UsageRecord, UsageSummary},
};
use crate::private_fs;

const DAY_MS: u64 = 86_400_000;

fn date(day: u64) -> String {
    let (year, month, dom) = crate::utc::civil_date(day);
    format!("{year:04}-{month:02}-{dom:02}")
}

fn identifier(value: &str) -> bool {
    if !(1..=96).contains(&value.len())
        || !value.as_bytes()[0].is_ascii_alphanumeric()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    ![
        "sk-",
        "sk_",
        "rk-",
        "aiza",
        "akia",
        "asia",
        "ghp_",
        "github_pat_",
        "xox",
        "bearer",
        "eyj",
        "ivbor",
        "api_key",
        "apikey",
        "secret",
        "token-",
    ]
    .iter()
    .any(|prefix| lower.starts_with(prefix))
}

fn valid_usage(r: &UsageRecord) -> bool {
    matches!(
        r.role.as_str(),
        "brain"
            | "speech"
            | "decide"
            | "decider"
            | "motor"
            | "verify"
            | "ground"
            | "vision"
            | "asr"
            | "tts"
    ) && identifier(&r.provider)
        && identifier(&r.model)
}

pub struct JsonlLedger {
    base_dir: PathBuf,
    access: Mutex<()>,
}

impl JsonlLedger {
    pub fn new(base_dir: PathBuf) -> io::Result<Self> {
        if !base_dir.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected absolute telemetry directory",
            ));
        }
        private_fs::create_private_dir(&base_dir)?;
        Ok(Self {
            base_dir,
            access: Mutex::new(()),
        })
    }

    pub fn base_dir(&self) -> &std::path::Path {
        &self.base_dir
    }

    fn append(&self, kind: &str, timestamp: u64, row: &impl Serialize) -> io::Result<()> {
        let day = date(timestamp / DAY_MS);
        if day.len() != 10 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid ledger date",
            ));
        }
        let mut line = serde_json::to_vec(row)?;
        line.push(b'\n');
        let _lock = self
            .access
            .lock()
            .map_err(|_| io::Error::other("Ledger lock poisoned"))?;
        let path = self.base_dir.join(format!("{kind}-{day}.jsonl"));
        let mut file = private_fs::append_private_upgrading(&path)?;
        // Isolate a partial last line left by an interrupted writer without
        // truncating or rewriting any earlier bytes.
        if file.metadata()?.len() > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut last = [0];
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                line.insert(0, b'\n');
            }
        }
        file.write_all(&line)?;
        file.flush()
    }

    // UTC calendar days including today. Enumerate existing files so an
    // all-history lookup never probes every day back to the Unix epoch.
    fn read<T: DeserializeOwned>(
        &self,
        kind: &str,
        days: usize,
        validate: impl Fn(&T, &str) -> bool,
    ) -> io::Result<Vec<T>> {
        if days == 0 {
            return Ok(Vec::new());
        }
        let today = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_secs()
            / 86400;
        let first = date(today.saturating_sub((days - 1) as u64));
        let last = date(today);
        let prefix = format!("{kind}-");
        let _lock = self
            .access
            .lock()
            .map_err(|_| io::Error::other("Ledger lock poisoned"))?;
        let mut paths = Vec::new();
        for entry in fs::read_dir(&self.base_dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(day) = name
                .to_str()
                .and_then(|s| s.strip_prefix(&prefix))
                .and_then(|s| s.strip_suffix(".jsonl"))
            else {
                continue;
            };
            if day.len() == 10
                && (first.as_str()..=last.as_str()).contains(&day)
                && entry.file_type()?.is_file()
            {
                paths.push((day.to_owned(), entry.path()));
            }
        }
        paths.sort_unstable();
        let mut rows = Vec::new();
        let mut skipped = 0usize;
        for (day, path) in paths {
            for line in BufReader::new(private_fs::open_private_upgrading(&path)?).split(b'\n') {
                match serde_json::from_slice::<T>(&line?) {
                    Ok(row) if validate(&row, &day) => rows.push(row),
                    _ => skipped += 1,
                }
            }
        }
        if skipped > 0 {
            tracing::warn!(kind, skipped, "Skipped invalid ledger records");
        }
        Ok(rows)
    }

    pub fn usage_records(&self, days: usize) -> io::Result<Vec<UsageRecord>> {
        let rows = self.read("usage", days, |r: &UsageRecord, day| {
            valid_usage(r) && date(r.timestamp_ms / DAY_MS) == day
        })?;
        Ok(rows.into_iter().map(UsageRecord::with_totals).collect())
    }

    pub fn usage_summary(&self, days: usize) -> io::Result<UsageSummary> {
        self.usage_records(days).map(UsageSummary::aggregate)
    }

    pub fn history_records(&self, days: usize) -> io::Result<Vec<HistoryRecord>> {
        self.read("history", days, |r: &HistoryRecord, day| {
            date(r.timestamp_ms / DAY_MS) == day
        })
    }

    pub fn find_history_steps(&self, session_id: Uuid) -> io::Result<Option<HistorySteps>> {
        self.find_history_steps_at(session_id, None)
    }

    pub fn find_history_steps_at(
        &self,
        session_id: Uuid,
        timestamp_ms: Option<u64>,
    ) -> io::Result<Option<HistorySteps>> {
        Ok(self
            .history_records(usize::MAX)?
            .into_iter()
            .filter(|r| {
                r.session_id == session_id
                    && timestamp_ms.is_none_or(|ts| ts == r.timestamp_ms)
                    && !r.steps.steps().is_empty()
            })
            .max_by_key(|r| r.timestamp_ms)
            .map(|r| r.steps))
    }

    pub fn latest_spatial_trace(&self, days: usize) -> io::Result<Option<(Uuid, u64)>> {
        Ok(self
            .history_records(days)?
            .into_iter()
            .filter(|r| {
                r.steps.steps().iter().any(|step| {
                    !matches!(
                        step.descriptor,
                        crate::telemetry::history::HistoryDescriptor::NonSpatial
                    )
                })
            })
            .max_by_key(|r| r.timestamp_ms)
            .map(|r| (r.session_id, r.timestamp_ms)))
    }

    pub fn latest_history_session(&self, days: usize) -> io::Result<Option<Uuid>> {
        Ok(self.latest_spatial_trace(days)?.map(|(id, _)| id))
    }

    pub fn action_records(
        &self,
        days: usize,
    ) -> io::Result<Vec<super::action_log::ActionLogRecord>> {
        self.read(
            "action_log",
            days,
            |r: &super::action_log::ActionLogRecord, day| date(r.timestamp_ms / DAY_MS) == day,
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn record_pointer_accuracy(
        &self,
        record: &crate::models::motor::telemetry::PointerAccuracyRecord,
    ) -> io::Result<()> {
        let safe = record.sanitized();
        self.append("pointer_accuracy", safe.timestamp_ms, &safe)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn pointer_accuracy_records(
        &self,
        days: usize,
    ) -> io::Result<Vec<crate::models::motor::telemetry::PointerAccuracyRecord>> {
        self.read(
            "pointer_accuracy",
            days,
            |r: &crate::models::motor::telemetry::PointerAccuracyRecord, day| {
                date(r.timestamp_ms / DAY_MS) == day
            },
        )
    }
}

impl TelemetrySink for JsonlLedger {
    fn record(&self, event: TelemetryEvent) -> io::Result<()> {
        let debug_console = cfg!(debug_assertions)
            || std::env::var_os("ARIES_DEBUG_CONSOLE").is_some_and(|v| v == "1");
        match event {
            TelemetryEvent::Usage(r) if valid_usage(&r) => {
                let r = r.with_totals();
                if debug_console {
                    let cost = match r.micro_usd {
                        Some(mu) => format!("${:.5}", mu as f64 / 1_000_000.0),
                        None => "n/a".to_string(),
                    };
                    eprintln!(
                        "[TOKENS] role={} provider={} model={} in={} (cached={}) out={} imgs={} retries={} cost={}",
                        r.role,
                        r.provider,
                        r.model,
                        r.input_tokens,
                        r.cached_tokens,
                        r.output_tokens,
                        r.images_sent,
                        r.retries,
                        cost
                    );
                }
                self.append("usage", r.timestamp_ms, &r)
            }
            TelemetryEvent::Usage(_) => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid telemetry route",
            )),
            // HistoryPoint and HistorySteps enforce bounds and ordering on
            // construction and deserialization. Neither exposes mutable data.
            TelemetryEvent::History(r) => {
                if debug_console {
                    eprintln!(
                        "[TIMING] state={:?} elapsed={}ms steps={}",
                        r.state,
                        r.elapsed_ms,
                        r.steps.steps().len()
                    );
                }
                self.append("history", r.timestamp_ms, &r)
            }
            TelemetryEvent::Action(r) => {
                if debug_console {
                    let reason = r
                        .reason
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| format!(" | reason={s}"))
                        .unwrap_or_default();
                    eprintln!(
                        "[ACTION] {:?} ({:?}) {} {} -> {:?}{}",
                        r.source,
                        r.permission_mode,
                        r.action_kind,
                        r.target_summary,
                        r.outcome,
                        reason
                    );
                }
                self.append("action_log", r.timestamp_ms, &r)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::motor::telemetry::{
        GroundingMethod, PointerAccuracyRecord, TargetHitOutcome,
    };

    #[test]
    fn pointer_accuracy_round_trips_and_sanitizes_before_write() {
        let dir = std::env::temp_dir().join(format!("aries-ptr-acc-test-{}", Uuid::new_v4()));
        let ledger = JsonlLedger::new(dir.clone()).expect("create temp ledger");
        let rec = PointerAccuracyRecord {
            timestamp_ms: super::super::action_log::now_unix_ms(),
            sequence: 7,
            observation_id: Some(99),
            method: GroundingMethod::Query,
            target_summary: "token sk-1234567890abcdef".into(),
            target_bounds: None,
            outcome: TargetHitOutcome::Unverified,
            pixel_error_px: Some(f32::NAN),
            sensitive_redacted: false,
        };
        ledger.record_pointer_accuracy(&rec).expect("append record");
        let rows = ledger.pointer_accuracy_records(1).expect("read records");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].sensitive_redacted);
        assert!(!rows[0].target_summary.contains("sk-1234567890abcdef"));
        assert_eq!(rows[0].pixel_error_px, None);
        assert_eq!(rows[0].observation_id, Some(99));
        assert_eq!(rows[0].outcome, TargetHitOutcome::Unverified);
    }
}
