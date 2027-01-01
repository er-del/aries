//! Deduplicate and reorder streamed text deltas by offset and attempt.
//!
//! Adapted from Freefall (`src/freefall/brain/stream_guard.py`, MIT license).

pub const MAX_PENDING: usize = 256;

/// A positioned text chunk emitted by a streaming transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta {
    pub text: String,
    pub offset: usize,
    pub attempt: u64,
}

impl Delta {
    pub fn new(text: impl Into<String>, offset: usize, attempt: u64) -> Self {
        Self {
            text: text.into(),
            offset,
            attempt,
        }
    }
}

/// Ensures each streamed character is forwarded at most once and in order.
#[derive(Default)]
pub struct StreamGuard {
    pub text: String,
    pub attempt: u64,
    got: String,
    pending: std::collections::BTreeMap<usize, String>,
    pub repeats: usize,
    pub reordered: usize,
    pub restarts: usize,
    pub diverged: Option<&'static str>,
}

impl StreamGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn missing(&self) -> usize {
        self.pending.len()
    }

    /// Forward an unpositioned chunk unchanged (the model may intentionally repeat lines).
    pub fn feed_plain(&mut self, text: &str) -> String {
        if self.diverged.is_some() {
            return String::new();
        }
        self.got.push_str(text);
        self.emit()
    }

    /// Forward a positioned chunk, buffering out-of-order arrivals and stopping on divergence.
    pub fn feed_delta(&mut self, chunk: Delta) -> String {
        if self.diverged.is_some() {
            return String::new();
        }
        if chunk.attempt < self.attempt {
            self.repeats += 1;
            return String::new();
        }
        if chunk.attempt > self.attempt {
            self.attempt = chunk.attempt;
            self.restarts += 1;
            self.got.clear();
            self.pending.clear();
        }
        let o = chunk.offset;
        let s = chunk.text;
        let end = match o.checked_add(s.len()) {
            Some(v) => v,
            None => return self.stop("chunk offset overflow"),
        };
        let have = self.got.len();
        if end <= have {
            if !self.got.is_char_boundary(o) || !self.got.is_char_boundary(end) {
                return self.stop("chunk split a UTF-8 character");
            }
            if self.got[o..end] != s {
                return self.stop("the same part of the reply arrived with different text");
            }
            self.repeats += 1;
            return String::new();
        }
        if o > have {
            if let Some(existing) = self.pending.get(&o) {
                if existing != &s {
                    return self.stop("the same part of the reply arrived with different text");
                }
                self.repeats += 1;
                return String::new();
            }
            if self.pending.len() >= MAX_PENDING {
                return self.stop("too many chunks out of order");
            }
            self.pending.insert(o, s);
            self.reordered += 1;
            return String::new();
        }
        if !self.got.is_char_boundary(o) {
            return self.stop("chunk split a UTF-8 character");
        }
        let overlap = have - o;
        if !s.is_char_boundary(overlap) || self.got[o..] != s[..overlap] {
            return self.stop("the same part of the reply arrived with different text");
        }
        self.got.push_str(&s[overlap..]);
        self.drain();
        self.emit()
    }

    fn drain(&mut self) {
        while let Some((&o, _)) = self.pending.first_key_value() {
            let have = self.got.len();
            if o > have {
                return;
            }
            let s = self.pending.pop_first().unwrap().1;
            let end = match o.checked_add(s.len()) {
                Some(v) => v,
                None => {
                    self.stop("chunk offset overflow");
                    return;
                }
            };
            if end <= have {
                if !self.got.is_char_boundary(o)
                    || !self.got.is_char_boundary(end)
                    || self.got[o..end] != s
                {
                    self.stop("the same part of the reply arrived with different text");
                    return;
                }
                continue;
            }
            let overlap = have - o;
            if !self.got.is_char_boundary(o)
                || !s.is_char_boundary(overlap)
                || self.got[o..] != s[..overlap]
            {
                self.stop("the same part of the reply arrived with different text");
                return;
            }
            self.got.push_str(&s[overlap..]);
        }
    }

    fn emit(&mut self) -> String {
        if self.diverged.is_some() {
            return String::new();
        }
        let n = self.text.len();
        if self.got.len() <= n {
            if !self.text.is_char_boundary(self.got.len())
                || self.text[..self.got.len()] != self.got
            {
                return self.stop("the model started its reply over with different lines");
            }
            return String::new();
        }
        if !self.got.is_char_boundary(n) || self.got[..n] != self.text {
            return self.stop("the model started its reply over with different lines");
        }
        let new = self.got[n..].to_owned();
        self.text = self.got.clone();
        new
    }

    fn stop(&mut self, why: &'static str) -> String {
        self.diverged = Some(why);
        self.pending.clear();
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_reorders_and_halts_on_divergence() {
        let mut g = StreamGuard::new();
        assert_eq!(g.feed_delta(Delta::new(" 20\n", 8, 0)), "");
        assert_eq!(g.reordered, 1);
        assert_eq!(g.feed_delta(Delta::new("click 10", 0, 0)), "click 10 20\n");
        assert_eq!(g.feed_delta(Delta::new("click 10", 0, 0)), "");
        assert_eq!(g.repeats, 1);
        // Retry with matching prefix emits only new suffix.
        assert_eq!(
            g.feed_delta(Delta::new("click 10 20\nwait 50\n", 0, 1)),
            "wait 50\n"
        );
        assert_eq!(g.restarts, 1);
        // Retry that disagrees with already-emitted text halts the turn.
        assert_eq!(g.feed_delta(Delta::new("click 99 99\n", 0, 2)), "");
        assert!(g.diverged.is_some());
        assert_eq!(g.feed_delta(Delta::new("more", 12, 2)), "");
    }
}
