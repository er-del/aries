//! Update card & one-time auto-update question state adapted from Benson's
//! `UpdateCardView.cs` and `UpdateQuestionWindow.cs`.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UpdateCardKind {
    #[default]
    Available,
    Updating,
    WhatsNew,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateCardState {
    pub visible: bool,
    pub kind: UpdateCardKind,
    pub title: String,
    pub message: String,
    pub lines: Vec<String>,
    pub yes_label: String,
    pub no_label: String,
    pub link_label: String,
}

impl UpdateCardState {
    pub fn available(version: &str, notes: Vec<String>) -> Self {
        Self {
            visible: true,
            kind: UpdateCardKind::Available,
            title: format!("Aries {version} is available"),
            message: "You can update now or keep working and install later.".into(),
            lines: notes,
            yes_label: "Update".into(),
            no_label: "Later".into(),
            link_label: "Release notes".into(),
        }
    }

    pub fn updating(version: &str) -> Self {
        Self {
            visible: true,
            kind: UpdateCardKind::Updating,
            title: format!("Updating to Aries {version}…"),
            message: "Downloading and verifying the release signature.".into(),
            lines: Vec::new(),
            yes_label: String::new(),
            no_label: String::new(),
            link_label: String::new(),
        }
    }

    pub fn whats_new(version: &str, highlights: Vec<String>) -> Self {
        Self {
            visible: true,
            kind: UpdateCardKind::WhatsNew,
            title: format!("What's new in Aries {version}"),
            message: String::new(),
            lines: highlights,
            yes_label: "Got it".into(),
            no_label: String::new(),
            link_label: "Full changelog".into(),
        }
    }

    pub fn dismissed() -> Self {
        Self::default()
    }
}

/// Closing the one-time auto-update question without clicking Yes is always treated as No.
pub fn resolve_update_question(choice: Option<bool>) -> bool {
    choice == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_card_and_question_defaults_to_no() {
        let card = UpdateCardState::available("0.2.0", vec!["Faster pill morph".into()]);
        assert!(card.visible);
        assert_eq!(card.kind, UpdateCardKind::Available);
        assert_eq!(card.yes_label, "Update");
        assert!(!resolve_update_question(None));
        assert!(!resolve_update_question(Some(false)));
        assert!(resolve_update_question(Some(true)));
    }
}
