//! Typed local ledger events.

use std::io;

use serde::{Deserialize, Serialize};

pub mod action_log;
pub mod history;
pub mod ledger;
pub mod pricing;
pub mod step_timing;
pub mod trace;
pub mod usage;

pub use action_log::{ActionLogRecord, ActionOutcome};
pub use history::{HistoryRecord, HistoryStep};
pub use ledger::JsonlLedger;
pub use pricing::{format_cost, quote_micro_usd};
pub use trace::{RequestTraceRecord, append_trace};
pub use usage::{ProviderUsageSummary, UsageRecord, UsageSummary};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryEvent {
    Usage(UsageRecord),
    History(HistoryRecord),
    Action(ActionLogRecord),
}

pub trait TelemetrySink: Send + Sync {
    fn record(&self, event: TelemetryEvent) -> io::Result<()>;
}
