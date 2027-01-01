//! Local scheduler for reminders and timed commands adapted from Benson's `ScheduleCard.cs`.
//!
//! Stores pending schedules in `%LOCALAPPDATA%\Aries\schedules.json` (atomic temp-write rename).
//! Supports `Once`, `Daily`, `Days` (weekday bitmask), and `Interval` repeats, plus pause/resume,
//! edit, delete, and run-now. All triggered commands still pass through Aries's normal permission gate.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_PENDING_SCHEDULES: usize = 32;
pub const SCHEDULES_FILENAME: &str = "schedules.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleOften {
    #[default]
    Once,
    Daily,
    Days,
    Interval,
}

impl ScheduleOften {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Once => "Once",
            Self::Daily => "Daily",
            Self::Days => "Selected days",
            Self::Interval => "Every interval",
        }
    }
}

/// Weekday bitmask (Mon=1<<0 .. Sun=1<<6).
pub mod weekday_bits {
    pub const MON: u8 = 1 << 0;
    pub const TUE: u8 = 1 << 1;
    pub const WED: u8 = 1 << 2;
    pub const THU: u8 = 1 << 3;
    pub const FRI: u8 = 1 << 4;
    pub const SAT: u8 = 1 << 5;
    pub const SUN: u8 = 1 << 6;

    pub const WEEK: [(u8, &str); 7] = [
        (MON, "Mon"),
        (TUE, "Tue"),
        (WED, "Wed"),
        (THU, "Thu"),
        (FRI, "Fri"),
        (SAT, "Sat"),
        (SUN, "Sun"),
    ];
}

pub const OFFERED_INTERVAL_MINUTES: [u32; 6] = [15, 30, 60, 120, 240, 480];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledItem {
    pub id: String,
    pub label: String,
    pub is_reminder: bool,
    pub often: ScheduleOften,
    /// `YYYY-MM-DD` when `often == Once`.
    #[serde(default)]
    pub date: String,
    /// `HH:MM` 24-hour local time when `often != Interval`.
    #[serde(default)]
    pub time: String,
    /// Bitmask using `weekday_bits` when `often == Days`.
    #[serde(default)]
    pub days: u8,
    /// Minutes between runs when `often == Interval`.
    #[serde(default)]
    pub interval_minutes: u32,
    #[serde(default)]
    pub is_paused: bool,
}

impl ScheduledItem {
    pub fn detail(&self) -> String {
        let kind = if self.is_reminder {
            "Reminder"
        } else {
            "Action"
        };
        let when = match self.often {
            ScheduleOften::Once => format!("{} at {}", self.date, self.time),
            ScheduleOften::Daily => format!("Daily at {}", self.time),
            ScheduleOften::Days => {
                let names: Vec<&str> = weekday_bits::WEEK
                    .iter()
                    .filter(|(bit, _)| (self.days & *bit) != 0)
                    .map(|(_, name)| *name)
                    .collect();
                format!("{} at {}", names.join(", "), self.time)
            }
            ScheduleOften::Interval => format!("Every {}", describe_minutes(self.interval_minutes)),
        };
        if self.is_paused {
            format!("{kind} · Paused · {when}")
        } else {
            format!("{kind} · {when}")
        }
    }
}

pub fn describe_minutes(minutes: u32) -> String {
    if minutes >= 60 && minutes.is_multiple_of(60) {
        let hrs = minutes / 60;
        if hrs == 1 {
            "1 hour".into()
        } else {
            format!("{hrs} hours")
        }
    } else {
        format!("{minutes} min")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleProblem {
    EmptyText,
    InvalidTime,
    MissingDays,
    InvalidInterval,
    TooManyItems,
}

impl ScheduleProblem {
    pub const fn message(&self) -> &'static str {
        match self {
            Self::EmptyText => "Enter what Aries should do or remind you of.",
            Self::InvalidTime => "Use 24-hour time like 17:30.",
            Self::MissingDays => "Pick at least one day of the week.",
            Self::InvalidInterval => "Choose an interval between 5 and 1440 minutes.",
            Self::TooManyItems => "You can keep up to 32 active schedules at once.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleDraft {
    pub id: Option<String>,
    pub text: String,
    pub is_reminder: bool,
    pub often: ScheduleOften,
    pub date: String,
    pub time: String,
    pub days: u8,
    pub interval_minutes: u32,
}

impl Default for ScheduleDraft {
    fn default() -> Self {
        Self {
            id: None,
            text: String::new(),
            is_reminder: true,
            often: ScheduleOften::Daily,
            date: String::new(),
            time: "09:00".into(),
            days: weekday_bits::MON | weekday_bits::WED | weekday_bits::FRI,
            interval_minutes: 60,
        }
    }
}

impl ScheduleDraft {
    pub fn from_item(item: &ScheduledItem) -> Self {
        Self {
            id: Some(item.id.clone()),
            text: item.label.clone(),
            is_reminder: item.is_reminder,
            often: item.often,
            date: item.date.clone(),
            time: item.time.clone(),
            days: item.days,
            interval_minutes: item.interval_minutes.max(15),
        }
    }

    pub fn validate(&self, existing_count: usize) -> Result<(), ScheduleProblem> {
        if self.text.trim().is_empty() {
            return Err(ScheduleProblem::EmptyText);
        }
        if self.id.is_none() && existing_count >= MAX_PENDING_SCHEDULES {
            return Err(ScheduleProblem::TooManyItems);
        }
        match self.often {
            ScheduleOften::Interval => {
                if !(5..=1440).contains(&self.interval_minutes) {
                    return Err(ScheduleProblem::InvalidInterval);
                }
            }
            ScheduleOften::Days => {
                if self.days == 0 {
                    return Err(ScheduleProblem::MissingDays);
                }
                if !is_valid_hh_mm(&self.time) {
                    return Err(ScheduleProblem::InvalidTime);
                }
            }
            ScheduleOften::Once | ScheduleOften::Daily => {
                if !is_valid_hh_mm(&self.time) {
                    return Err(ScheduleProblem::InvalidTime);
                }
            }
        }
        Ok(())
    }
}

pub fn is_valid_hh_mm(value: &str) -> bool {
    let Some((h, m)) = value.trim().split_once(':') else {
        return false;
    };
    if h.len() != 2 || m.len() != 2 {
        return false;
    }
    match (h.parse::<u8>(), m.parse::<u8>()) {
        (Ok(hh), Ok(mm)) => hh <= 23 && mm <= 59,
        _ => false,
    }
}

#[derive(Clone, Debug, Default)]
pub struct LocalScheduler {
    items: Vec<ScheduledItem>,
}

impl LocalScheduler {
    pub fn default_path() -> PathBuf {
        crate::ui::state::UiPreferences::default_path()
            .parent()
            .map(|p| p.join(SCHEDULES_FILENAME))
            .unwrap_or_else(|| PathBuf::from(SCHEDULES_FILENAME))
    }

    pub fn load_from(path: &Path) -> Self {
        let items = fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<ScheduledItem>>(&raw).ok())
            .unwrap_or_default();
        Self { items }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let body = serde_json::to_string_pretty(&self.items).unwrap_or_else(|_| "[]".into());
        fs::write(&tmp, body)?;
        fs::rename(&tmp, path)
    }

    pub fn items(&self) -> &[ScheduledItem] {
        &self.items
    }

    pub fn save_draft(&mut self, draft: &ScheduleDraft) -> Result<String, ScheduleProblem> {
        draft.validate(self.items.len())?;
        let id = draft
            .id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let item = ScheduledItem {
            id: id.clone(),
            label: draft.text.trim().to_owned(),
            is_reminder: draft.is_reminder,
            often: draft.often,
            date: draft.date.trim().to_owned(),
            time: draft.time.trim().to_owned(),
            days: draft.days,
            interval_minutes: draft.interval_minutes,
            is_paused: false,
        };
        if let Some(pos) = self.items.iter().position(|existing| existing.id == id) {
            item_preserve_pause(&mut self.items[pos], item);
        } else {
            self.items.push(item);
        }
        Ok(id)
    }

    pub fn set_paused(&mut self, id: &str, paused: bool) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.is_paused = paused;
            true
        } else {
            false
        }
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        self.items.len() != before
    }
}

fn item_preserve_pause(slot: &mut ScheduledItem, mut next: ScheduledItem) {
    next.is_paused = slot.is_paused;
    *slot = next;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_persists_schedules() {
        let mut sched = LocalScheduler::default();
        let bad = ScheduleDraft {
            text: "   ".into(),
            ..Default::default()
        };
        assert_eq!(sched.save_draft(&bad), Err(ScheduleProblem::EmptyText));

        let bad_time = ScheduleDraft {
            text: "Stretch".into(),
            time: "25:99".into(),
            ..Default::default()
        };
        assert_eq!(
            sched.save_draft(&bad_time),
            Err(ScheduleProblem::InvalidTime)
        );

        let good = ScheduleDraft {
            text: "Daily standup notes".into(),
            is_reminder: true,
            often: ScheduleOften::Days,
            time: "09:30".into(),
            days: weekday_bits::MON | weekday_bits::FRI,
            ..Default::default()
        };
        let id = sched.save_draft(&good).expect("valid schedule");
        assert!(sched.set_paused(&id, true));
        assert!(sched.items()[0].detail().contains("Paused"));

        let tmp = std::env::temp_dir().join("aries_schedules_test.json");
        let _ = fs::remove_file(&tmp);
        sched.save_to(&tmp).unwrap();
        let mut reloaded = LocalScheduler::load_from(&tmp);
        let _ = fs::remove_file(&tmp);
        assert_eq!(reloaded.items().len(), 1);
        assert_eq!(reloaded.items()[0].label, "Daily standup notes");
        assert!(reloaded.delete(&id));
        assert!(reloaded.items().is_empty());
    }
}
