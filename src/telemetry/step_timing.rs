//! Per-step latency instrumentation for Aries turns.
//!
//! Records elapsed milliseconds from turn start for each stage:
//! `SpeechEnd`, `ModelReply`, `ScreenRead`, `Decider`, `Permission`, `Action`, `Verify`.
//! Writes compact JSONL lines to `%LOCALAPPDATA%\Aries\telemetry\step_timing-YYYY-MM-DD.jsonl`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStage {
    SpeechEnd,
    ModelReply,
    ScreenRead,
    Decider,
    Permission,
    Action,
    Verify,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageMark {
    pub stage: StepStage,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepTimingRecord {
    pub turn_id: String,
    pub total_ms: u64,
    pub stages: Vec<StageMark>,
}

/// Lightweight turn timer that accumulates stage timestamps without blocking.
pub struct StepTimer {
    turn_id: String,
    started: Instant,
    stages: Vec<StageMark>,
}

impl StepTimer {
    pub fn start(turn_id: impl Into<String>) -> Self {
        Self {
            turn_id: turn_id.into(),
            started: Instant::now(),
            stages: Vec::with_capacity(7),
        }
    }

    pub fn mark(&mut self, stage: StepStage) {
        let elapsed_ms = self.started.elapsed().as_millis() as u64;
        self.stages.push(StageMark { stage, elapsed_ms });
    }

    pub fn to_record(&self) -> StepTimingRecord {
        let total_ms = self
            .stages
            .last()
            .map(|s| s.elapsed_ms)
            .unwrap_or_else(|| self.started.elapsed().as_millis() as u64);
        StepTimingRecord {
            turn_id: self.turn_id.clone(),
            total_ms,
            stages: self.stages.clone(),
        }
    }

    /// Appends one JSONL timing line. Creates parent directories if needed.
    pub fn flush_jsonl(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        let line = serde_json::to_string(&self.to_record())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        writeln!(file, "{line}")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_timer_records_all_seven_stages_in_ms() {
        let mut t = StepTimer::start("turn-1");
        t.mark(StepStage::SpeechEnd);
        t.mark(StepStage::ModelReply);
        t.mark(StepStage::ScreenRead);
        t.mark(StepStage::Decider);
        t.mark(StepStage::Permission);
        t.mark(StepStage::Action);
        t.mark(StepStage::Verify);
        let rec = t.to_record();
        assert_eq!(rec.turn_id, "turn-1");
        assert_eq!(rec.stages.len(), 7);
        assert_eq!(rec.stages[0].stage, StepStage::SpeechEnd);
        assert_eq!(rec.stages[6].stage, StepStage::Verify);
    }

    #[test]
    fn step_timer_flushes_valid_jsonl_line() {
        let path = std::env::temp_dir().join("aries_step_timing_test.jsonl");
        let _ = fs::remove_file(&path);
        let mut t = StepTimer::start("turn-jsonl");
        t.mark(StepStage::SpeechEnd);
        t.mark(StepStage::Action);
        t.flush_jsonl(&path).expect("flush jsonl");
        let contents = fs::read_to_string(&path).expect("read back");
        let _ = fs::remove_file(&path);
        let parsed: StepTimingRecord =
            serde_json::from_str(contents.trim()).expect("valid jsonl record");
        assert_eq!(parsed.turn_id, "turn-jsonl");
        assert_eq!(parsed.stages.len(), 2);
    }
}
