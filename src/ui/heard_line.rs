//! Live caption fitting helper adapted from Benson's `HeardLine.cs` / `LiveCaption`.
//!
//! Splits live recognized speech into confident ("sure") and interim ("unsure") spans
//! and trims older leading words cleanly when bar width is tight so the latest spoken
//! words always stay visible.
//!
//! Adapted from Benson (MIT License, Copyright (c) 2026 Kenvero).

/// One recognized word with a flag indicating whether speech recognition has finalized it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptionWord {
    pub text: String,
    pub confident: bool,
}

/// Fitted two-span output rendered by the `HeardLine` Slint component.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FittedCaption {
    pub sure: String,
    pub unsure: String,
    pub spoken: String,
}

/// Live caption buffer for voice input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveCaption {
    words: Vec<CaptionWord>,
}

impl LiveCaption {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_text(&self) -> bool {
        !self.words.is_empty()
    }

    pub fn clear(&mut self) {
        self.words.clear();
    }

    pub fn set_text(&mut self, final_text: &str, interim_text: &str) {
        self.words.clear();
        let redacted_final = crate::privacy_shield::redact_secrets(final_text);
        let redacted_interim = crate::privacy_shield::redact_secrets(interim_text);
        for w in redacted_final.split_whitespace() {
            self.words.push(CaptionWord {
                text: w.to_owned(),
                confident: true,
            });
        }
        for w in redacted_interim.split_whitespace() {
            self.words.push(CaptionWord {
                text: w.to_owned(),
                confident: false,
            });
        }
    }

    pub fn spoken(&self) -> String {
        self.words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Fit words within `max_chars` (or using a custom predicate), dropping oldest leading
    /// words first so the user always sees what they just said.
    pub fn fit(&self, fits: impl Fn(&str) -> bool) -> FittedCaption {
        let spoken = self.spoken();
        if self.words.is_empty() {
            return FittedCaption::default();
        }

        let mut start = 0usize;
        while start + 1 < self.words.len() {
            let candidate = self.words[start..]
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if fits(&candidate) {
                break;
            }
            start += 1;
        }

        let slice = &self.words[start..];
        let mut sure = Vec::new();
        let mut unsure = Vec::new();
        let mut seen_unsure = false;
        for w in slice {
            if !w.confident {
                seen_unsure = true;
            }
            if seen_unsure {
                unsure.push(w.text.as_str());
            } else {
                sure.push(w.text.as_str());
            }
        }

        let mut sure_str = sure.join(" ");
        let mut unsure_str = unsure.join(" ");
        if start > 0 {
            if !sure_str.is_empty() {
                sure_str.insert(0, '…');
            } else if !unsure_str.is_empty() {
                unsure_str.insert(0, '…');
            }
        }

        FittedCaption {
            sure: sure_str,
            unsure: unsure_str,
            spoken,
        }
    }

    /// Convenience helper when only a character budget is known (e.g. Slint bar width).
    pub fn fit_chars(&self, max_chars: usize) -> FittedCaption {
        self.fit(|s| s.chars().count() <= max_chars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sure_and_unsure_words_and_trims_leading() {
        let mut cap = LiveCaption::new();
        cap.set_text("open the chrome", "browser now");
        assert!(cap.has_text());

        let full = cap.fit_chars(64);
        assert_eq!(full.sure, "open the chrome");
        assert_eq!(full.unsure, "browser now");
        assert_eq!(full.spoken, "open the chrome browser now");

        let tight = cap.fit_chars(18);
        assert_eq!(tight.sure, "…chrome");
        assert_eq!(tight.unsure, "browser now");
        assert_eq!(tight.spoken, "open the chrome browser now");

        cap.clear();
        assert!(!cap.has_text());
        assert_eq!(cap.fit_chars(40), FittedCaption::default());
    }

    #[test]
    fn redacts_secrets_from_live_caption() {
        let mut cap = LiveCaption::new();
        cap.set_text("use key sk-1234567890abcdefghijklmnop", "please");
        assert!(!cap.spoken().contains("sk-1234567890abcdefghijklmnop"));
        let fitted = cap.fit_chars(80);
        assert!(!fitted.sure.contains("sk-1234567890abcdefghijklmnop"));
        assert!(fitted.unsure.contains("please"));
    }
}
