//! Searchable model picker state adapted from Benson's `OpenRouterModelPickerControl.cs`.
//!
//! Provides quick-pick chips, case-insensitive search across name/model ID, right-aligned
//! pricing labels, and an amber warning banner when the catalog fails to refresh or the
//! selected model is missing from the live catalog.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelPickerRow {
    pub id: String,
    pub name: String,
    pub price_label: String,
    pub tooltip: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelQuickPick {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Default)]
pub struct ModelPickerState {
    pub all_models: Vec<ModelPickerRow>,
    pub quick_picks: Vec<ModelQuickPick>,
    pub selected_model_id: String,
    pub query: String,
    pub loading: bool,
    pub fetch_error: Option<String>,
}

impl ModelPickerState {
    pub fn new(selected_model_id: impl Into<String>) -> Self {
        Self {
            selected_model_id: selected_model_id.into(),
            ..Default::default()
        }
    }

    pub fn filtered_rows(&self) -> Vec<ModelPickerRow> {
        let q = self.query.trim().to_ascii_lowercase();
        self.all_models
            .iter()
            .filter(|row| {
                q.is_empty()
                    || row.id.to_ascii_lowercase().contains(&q)
                    || row.name.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .map(|mut row| {
                row.selected = row.id.eq_ignore_ascii_case(&self.selected_model_id);
                row
            })
            .collect()
    }

    pub fn select(&mut self, id: &str) {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            self.selected_model_id = trimmed.to_owned();
        }
    }

    pub fn warning_banner(&self) -> Option<String> {
        if self.fetch_error.is_some() {
            return Some(
                "Could not refresh the model catalog. Your current model ID will still be used."
                    .into(),
            );
        }
        if !self.loading
            && !self.all_models.is_empty()
            && !self.selected_model_id.is_empty()
            && !self
                .all_models
                .iter()
                .any(|m| m.id.eq_ignore_ascii_case(&self.selected_model_id))
        {
            return Some(format!(
                "Selected model \"{}\" is not in the live vision/tool catalog.",
                self.selected_model_id
            ));
        }
        None
    }

    pub fn caption(&self) -> String {
        if self.loading && self.all_models.is_empty() {
            return "Loading models…".into();
        }
        if self.all_models.is_empty() {
            return if self.fetch_error.is_some() {
                "Model list unavailable. Click refresh to retry.".into()
            } else {
                "No compatible models loaded yet.".into()
            };
        }
        let shown = self.filtered_rows().len();
        if self.query.trim().is_empty() {
            format!(
                "{} models with vision and tool calling",
                self.all_models.len()
            )
        } else {
            format!(
                "{shown} of {} models with vision and tool calling",
                self.all_models.len()
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_selects_and_warns_for_missing_model() {
        let mut picker = ModelPickerState::new("gemini-live-1");
        picker.all_models = vec![
            ModelPickerRow {
                id: "gemini-3.5-flash-lite".into(),
                name: "Gemini 3.5 Flash Lite".into(),
                price_label: "Free tier".into(),
                tooltip: "Fast vision model".into(),
                selected: false,
            },
            ModelPickerRow {
                id: "qwen/qwen3.8-27b".into(),
                name: "Qwen 3.8 27B".into(),
                price_label: "Free".into(),
                tooltip: "Groq vision model".into(),
                selected: false,
            },
        ];

        assert!(picker.warning_banner().unwrap().contains("gemini-live-1"));
        picker.select("gemini-3.5-flash-lite");
        assert!(picker.warning_banner().is_none());

        picker.query = "qwen".into();
        let rows = picker.filtered_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "qwen/qwen3.8-27b");
        assert!(picker.caption().starts_with("1 of 2"));
    }
}
