//! Incremental JSON state-machine scanners for streamed tool-call arguments.
//! Adapted from Benson's `StreamingActionScanner.cs` and `StreamingSayScanner.cs` (MIT).
//! These scanners are read-only observers on partial JSON text: they never execute
//! desktop actions directly, leaving full-batch validation to control's owner gate.

use serde_json::Value;

/// Maximum number of Unicode scalar values buffered for a single streamed action object.
pub(crate) const MAX_ACTION_BUFFER_CHARS: usize = 2 * 1024 * 1024;

/// Maximum number of Unicode scalar values emitted from a streamed top-level `"say"` field.
pub(crate) const MAX_SAY_CHARS: usize = 256 * 1024;

const HOW_TO_KEY: &str = "tells_how";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionPhase {
    ScanningRoot,
    ReadingKey,
    AwaitingColon,
    AwaitingArray,
    InsideArray,
    CapturingObject,
    Finished,
    Halted,
}

/// Incremental JSON state machine that emits complete object values from a root-level
/// `"steps": [...]` or `"actions": [...]` array (or a single configured key) the instant
/// each object's closing `}` arrives. Halts cleanly on the first decode error, unexpected
/// non-object array element, or buffer overflow so post-stream index alignment stays exact.
#[derive(Debug)]
pub(crate) struct StreamingActionScanner {
    target_key: Option<&'static str>,
    phase: ActionPhase,
    brace_depth: usize,
    bracket_depth: usize,
    expecting_top_level_key: bool,
    in_string: bool,
    escaped: bool,
    current_key: String,
    key_overflowed: bool,
    action_buffer: String,
    action_buffer_chars: usize,
    action_brace_depth: usize,
    emitted_count: usize,
}

impl Default for StreamingActionScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingActionScanner {
    /// Creates a scanner that matches the first root-level `"steps"` or `"actions"` array.
    pub(crate) fn new() -> Self {
        Self::with_target(None)
    }

    /// Creates a scanner restricted to a single root-level array property name.
    #[allow(dead_code)]
    pub(crate) fn for_key(target_key: &'static str) -> Self {
        Self::with_target(Some(target_key))
    }

    fn with_target(target_key: Option<&'static str>) -> Self {
        Self {
            target_key,
            phase: ActionPhase::ScanningRoot,
            brace_depth: 0,
            bracket_depth: 0,
            expecting_top_level_key: false,
            in_string: false,
            escaped: false,
            current_key: String::with_capacity(16),
            key_overflowed: false,
            action_buffer: String::with_capacity(256),
            action_buffer_chars: 0,
            action_brace_depth: 0,
            emitted_count: 0,
        }
    }

    /// Total number of complete JSON objects emitted since creation or the last `reset`.
    pub(crate) fn emitted_count(&self) -> usize {
        self.emitted_count
    }

    /// Returns `true` if scanning halted due to malformed JSON, an unexpected non-object
    /// array element, or exceeding `MAX_ACTION_BUFFER_CHARS`.
    pub(crate) fn halted(&self) -> bool {
        self.phase == ActionPhase::Halted
    }

    /// Returns `true` if the target array completed cleanly or the scanner halted.
    #[allow(dead_code)]
    pub(crate) fn is_finished(&self) -> bool {
        matches!(self.phase, ActionPhase::Finished | ActionPhase::Halted)
    }

    /// Resets scanner state for reuse while preserving its configured target key.
    #[allow(dead_code)]
    pub(crate) fn reset(&mut self) {
        self.phase = ActionPhase::ScanningRoot;
        self.brace_depth = 0;
        self.bracket_depth = 0;
        self.expecting_top_level_key = false;
        self.in_string = false;
        self.escaped = false;
        self.current_key.clear();
        self.key_overflowed = false;
        self.action_buffer.clear();
        self.action_buffer_chars = 0;
        self.action_brace_depth = 0;
        self.emitted_count = 0;
    }

    /// Feeds the next partial JSON delta and calls `on_action` for each newly completed object.
    pub(crate) fn feed(&mut self, delta: &str, mut on_action: impl FnMut(Value)) {
        if delta.is_empty() || matches!(self.phase, ActionPhase::Finished | ActionPhase::Halted) {
            return;
        }

        let max_key_len = self.target_key.map_or(7, str::len);
        for ch in delta.chars() {
            match self.phase {
                ActionPhase::Finished | ActionPhase::Halted => return,
                ActionPhase::ScanningRoot => self.process_scanning_root(ch),
                ActionPhase::ReadingKey => {
                    if self.escaped {
                        self.key_overflowed = true;
                        self.escaped = false;
                    } else if ch == '\\' {
                        self.escaped = true;
                        self.key_overflowed = true;
                    } else if ch == '"' {
                        self.expecting_top_level_key = false;
                        let matched = !self.key_overflowed
                            && match self.target_key {
                                Some(key) => self.current_key == key,
                                None => matches!(self.current_key.as_str(), "actions" | "steps"),
                            };
                        self.phase = if matched {
                            ActionPhase::AwaitingColon
                        } else {
                            ActionPhase::ScanningRoot
                        };
                    } else if !self.key_overflowed {
                        if self.current_key.len() + ch.len_utf8() <= max_key_len {
                            self.current_key.push(ch);
                        } else {
                            self.key_overflowed = true;
                        }
                    }
                }
                ActionPhase::AwaitingColon => {
                    if is_json_whitespace(ch) {
                        continue;
                    }
                    if ch == ':' {
                        self.phase = ActionPhase::AwaitingArray;
                    } else {
                        self.phase = ActionPhase::ScanningRoot;
                        self.process_scanning_root(ch);
                    }
                }
                ActionPhase::AwaitingArray => {
                    if is_json_whitespace(ch) {
                        continue;
                    }
                    if ch == '[' {
                        self.phase = ActionPhase::InsideArray;
                    } else {
                        self.phase = ActionPhase::ScanningRoot;
                        self.process_scanning_root(ch);
                    }
                }
                ActionPhase::InsideArray => {
                    if is_json_whitespace(ch) || ch == ',' {
                        continue;
                    }
                    if ch == '{' {
                        self.action_buffer.clear();
                        self.action_buffer.push('{');
                        self.action_buffer_chars = 1;
                        self.action_brace_depth = 1;
                        self.in_string = false;
                        self.escaped = false;
                        self.phase = ActionPhase::CapturingObject;
                    } else if ch == ']' {
                        self.phase = ActionPhase::Finished;
                    } else {
                        self.phase = ActionPhase::Halted;
                        return;
                    }
                }
                ActionPhase::CapturingObject => {
                    if self.action_buffer_chars >= MAX_ACTION_BUFFER_CHARS {
                        self.action_buffer.clear();
                        self.action_buffer_chars = 0;
                        self.phase = ActionPhase::Halted;
                        return;
                    }
                    self.action_buffer.push(ch);
                    self.action_buffer_chars += 1;
                    if self.in_string {
                        if self.escaped {
                            self.escaped = false;
                        } else if ch == '\\' {
                            self.escaped = true;
                        } else if ch == '"' {
                            self.in_string = false;
                        }
                    } else if ch == '"' {
                        self.in_string = true;
                    } else if ch == '{' {
                        self.action_brace_depth += 1;
                    } else if ch == '}' {
                        self.action_brace_depth -= 1;
                        if self.action_brace_depth == 0 {
                            let parsed = serde_json::from_str::<Value>(&self.action_buffer);
                            self.action_buffer.clear();
                            self.action_buffer_chars = 0;
                            match parsed {
                                Ok(value) if value.is_object() => {
                                    self.phase = ActionPhase::InsideArray;
                                    self.emitted_count += 1;
                                    on_action(value);
                                }
                                _ => {
                                    self.phase = ActionPhase::Halted;
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn process_scanning_root(&mut self, ch: char) {
        if self.in_string {
            if self.escaped {
                self.escaped = false;
            } else if ch == '\\' {
                self.escaped = true;
            } else if ch == '"' {
                self.in_string = false;
            }
            return;
        }

        match ch {
            '{' => {
                self.brace_depth += 1;
                if self.brace_depth == 1 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = true;
                }
            }
            '}' => {
                self.brace_depth = self.brace_depth.saturating_sub(1);
                if self.brace_depth == 0 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = false;
                }
            }
            '[' => {
                self.bracket_depth += 1;
            }
            ']' => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
            }
            ',' => {
                if self.brace_depth == 1 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = true;
                }
            }
            ':' => {
                if self.brace_depth == 1 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = false;
                }
            }
            '"' => {
                if self.brace_depth == 1 && self.bracket_depth == 0 && self.expecting_top_level_key
                {
                    self.current_key.clear();
                    self.key_overflowed = false;
                    self.escaped = false;
                    self.phase = ActionPhase::ReadingKey;
                } else {
                    self.in_string = true;
                    self.escaped = false;
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SayPhase {
    Scanning,
    ReadingTopLevelKey,
    AwaitingColon,
    AwaitingValue,
    ReadingSayString,
    ReadingSayEscape,
    ReadingSayUnicode,
    Finished,
}

/// Incremental JSON state machine that emits unescaped UTF-8 deltas strictly from a
/// top-level `"say": "..."` string field (brace depth 1, outside arrays and nested objects).
/// Handles chunk-split escape sequences and UTF-16 surrogate pairs without losing characters
/// or emitting lone surrogates.
#[derive(Debug)]
pub(crate) struct StreamingSayScanner {
    holds_how_to: bool,
    phase: SayPhase,
    brace_depth: usize,
    bracket_depth: usize,
    expecting_top_level_key: bool,
    in_string: bool,
    escaped: bool,
    key_buf: String,
    key_overflowed: bool,
    is_how_to_value: bool,
    unicode_digits_read: u8,
    unicode_value: u16,
    pending_high_surrogate: Option<u16>,
    emitted_chars: usize,
}

impl Default for StreamingSayScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingSayScanner {
    /// Creates a scanner that emits the top-level `"say"` field without `"tells_how"` holdback.
    pub(crate) fn new() -> Self {
        Self::with_holds_how_to(false)
    }

    /// Creates a scanner that optionally suppresses `"say"` when `"tells_how": true` precedes it.
    #[allow(dead_code)]
    pub(crate) fn with_holds_how_to(holds_how_to: bool) -> Self {
        Self {
            holds_how_to,
            phase: SayPhase::Scanning,
            brace_depth: 0,
            bracket_depth: 0,
            expecting_top_level_key: false,
            in_string: false,
            escaped: false,
            key_buf: String::with_capacity(16),
            key_overflowed: false,
            is_how_to_value: false,
            unicode_digits_read: 0,
            unicode_value: 0,
            pending_high_surrogate: None,
            emitted_chars: 0,
        }
    }

    /// Returns `true` once the `"say"` string ends, is suppressed/non-string, hits an invalid
    /// `\u` escape, or reaches `MAX_SAY_CHARS`.
    pub(crate) fn is_finished(&self) -> bool {
        self.phase == SayPhase::Finished
    }

    /// Total number of decoded Unicode scalar values emitted since creation or the last `reset`.
    #[allow(dead_code)]
    pub(crate) fn emitted_chars(&self) -> usize {
        self.emitted_chars
    }

    /// Resets scanner state for reuse while preserving `holds_how_to`.
    #[allow(dead_code)]
    pub(crate) fn reset(&mut self) {
        self.phase = SayPhase::Scanning;
        self.brace_depth = 0;
        self.bracket_depth = 0;
        self.expecting_top_level_key = false;
        self.in_string = false;
        self.escaped = false;
        self.key_buf.clear();
        self.key_overflowed = false;
        self.is_how_to_value = false;
        self.unicode_digits_read = 0;
        self.unicode_value = 0;
        self.pending_high_surrogate = None;
        self.emitted_chars = 0;
    }

    /// Cleans double-escaped quotation marks (`\"`) produced by some models.
    #[allow(dead_code)]
    pub(crate) fn unescaped(say: &str) -> String {
        say.replace("\\\"", "\"")
    }

    /// Feeds the next partial JSON delta and invokes `on_say` with any newly decoded text.
    pub(crate) fn feed(&mut self, delta: &str, mut on_say: impl FnMut(&str)) {
        if delta.is_empty() || self.phase == SayPhase::Finished {
            return;
        }

        let max_key_len = if self.holds_how_to {
            HOW_TO_KEY.len()
        } else {
            3
        };
        let mut output = String::new();

        for ch in delta.chars() {
            if self.phase == SayPhase::Finished {
                break;
            }
            match self.phase {
                SayPhase::Finished => break,
                SayPhase::Scanning => self.process_scanning(ch),
                SayPhase::ReadingTopLevelKey => {
                    if self.escaped {
                        self.key_overflowed = true;
                        self.escaped = false;
                    } else if ch == '\\' {
                        self.escaped = true;
                        self.key_overflowed = true;
                    } else if ch == '"' {
                        self.expecting_top_level_key = false;
                        self.is_how_to_value =
                            self.holds_how_to && !self.key_overflowed && self.key_buf == HOW_TO_KEY;
                        let is_say = !self.key_overflowed && self.key_buf == "say";
                        self.phase = if self.is_how_to_value || is_say {
                            SayPhase::AwaitingColon
                        } else {
                            SayPhase::Scanning
                        };
                    } else if !self.key_overflowed {
                        if self.key_buf.len() + ch.len_utf8() <= max_key_len {
                            self.key_buf.push(ch);
                        } else {
                            self.key_overflowed = true;
                        }
                    }
                }
                SayPhase::AwaitingColon => {
                    if is_json_whitespace(ch) {
                        continue;
                    }
                    if ch == ':' {
                        self.phase = SayPhase::AwaitingValue;
                    } else {
                        self.phase = SayPhase::Scanning;
                        self.process_scanning(ch);
                    }
                }
                SayPhase::AwaitingValue => {
                    if is_json_whitespace(ch) {
                        continue;
                    }
                    if self.is_how_to_value {
                        self.is_how_to_value = false;
                        if ch == 't' {
                            self.phase = SayPhase::Finished;
                        } else {
                            self.phase = SayPhase::Scanning;
                            self.process_scanning(ch);
                        }
                    } else if ch == '"' {
                        self.phase = SayPhase::ReadingSayString;
                    } else {
                        self.phase = SayPhase::Finished;
                    }
                }
                SayPhase::ReadingSayString => {
                    if ch == '\\' {
                        self.phase = SayPhase::ReadingSayEscape;
                    } else if ch == '"' {
                        self.flush_pending_surrogate(&mut output);
                        self.phase = SayPhase::Finished;
                    } else {
                        self.emit_char(&mut output, ch);
                    }
                }
                SayPhase::ReadingSayEscape => {
                    if ch == 'u' {
                        self.unicode_digits_read = 0;
                        self.unicode_value = 0;
                        self.phase = SayPhase::ReadingSayUnicode;
                    } else {
                        let decoded = match ch {
                            '"' => '"',
                            '\\' => '\\',
                            '/' => '/',
                            'b' => '\u{0008}',
                            'f' => '\u{000C}',
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            other => other,
                        };
                        self.phase = SayPhase::ReadingSayString;
                        self.emit_char(&mut output, decoded);
                    }
                }
                SayPhase::ReadingSayUnicode => {
                    let Some(digit) = hex_value(ch) else {
                        self.flush_pending_surrogate(&mut output);
                        self.phase = SayPhase::Finished;
                        break;
                    };
                    self.unicode_value = (self.unicode_value << 4) | digit;
                    self.unicode_digits_read += 1;
                    if self.unicode_digits_read == 4 {
                        let unit = self.unicode_value;
                        self.phase = SayPhase::ReadingSayString;
                        self.emit_utf16_unit(&mut output, unit);
                    }
                }
            }
        }

        if !output.is_empty() {
            on_say(&output);
        }
    }

    fn emit_char(&mut self, output: &mut String, ch: char) {
        self.flush_pending_surrogate(output);
        self.push_scalar(output, ch);
    }

    fn emit_utf16_unit(&mut self, output: &mut String, unit: u16) {
        if let Some(hi) = self.pending_high_surrogate.take() {
            if (0xDC00..=0xDFFF).contains(&unit) {
                let code =
                    0x10000 + (((u32::from(hi) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                let ch = char::from_u32(code).unwrap_or('\u{FFFD}');
                self.push_scalar(output, ch);
                return;
            }
            self.push_scalar(output, '\u{FFFD}');
            if self.phase == SayPhase::Finished {
                return;
            }
        }

        if (0xD800..=0xDBFF).contains(&unit) {
            self.pending_high_surrogate = Some(unit);
        } else if (0xDC00..=0xDFFF).contains(&unit) {
            self.push_scalar(output, '\u{FFFD}');
        } else {
            let ch = char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}');
            self.push_scalar(output, ch);
        }
    }

    fn flush_pending_surrogate(&mut self, output: &mut String) {
        if self.pending_high_surrogate.take().is_some() {
            self.push_scalar(output, '\u{FFFD}');
        }
    }

    fn push_scalar(&mut self, output: &mut String, ch: char) {
        if self.emitted_chars >= MAX_SAY_CHARS {
            self.pending_high_surrogate = None;
            self.phase = SayPhase::Finished;
            return;
        }
        output.push(ch);
        self.emitted_chars += 1;
    }

    fn process_scanning(&mut self, ch: char) {
        if self.in_string {
            if self.escaped {
                self.escaped = false;
            } else if ch == '\\' {
                self.escaped = true;
            } else if ch == '"' {
                self.in_string = false;
            }
            return;
        }

        match ch {
            '{' => {
                self.brace_depth += 1;
                if self.brace_depth == 1 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = true;
                }
            }
            '}' => {
                self.brace_depth = self.brace_depth.saturating_sub(1);
                if self.brace_depth == 0 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = false;
                }
            }
            '[' => {
                self.bracket_depth += 1;
            }
            ']' => {
                self.bracket_depth = self.bracket_depth.saturating_sub(1);
            }
            ',' => {
                if self.brace_depth == 1 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = true;
                }
            }
            ':' => {
                if self.brace_depth == 1 && self.bracket_depth == 0 {
                    self.expecting_top_level_key = false;
                }
            }
            '"' => {
                if self.brace_depth == 1 && self.bracket_depth == 0 && self.expecting_top_level_key
                {
                    self.key_buf.clear();
                    self.key_overflowed = false;
                    self.escaped = false;
                    self.phase = SayPhase::ReadingTopLevelKey;
                } else {
                    self.in_string = true;
                    self.escaped = false;
                }
            }
            _ => {}
        }
    }
}

fn is_json_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\r' | '\n')
}

fn hex_value(ch: char) -> Option<u16> {
    match ch {
        '0'..='9' => Some(u16::from(ch as u8 - b'0')),
        'a'..='f' => Some(u16::from(ch as u8 - b'a' + 10)),
        'A'..='F' => Some(u16::from(ch as u8 - b'A' + 10)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn action_scanner_emits_steps_and_actions_char_by_char() {
        let payload = r#"{"say":"hi","steps":[{"click":{"target":{"point":{"x":0.5,"y":0.25}}}},{"type_text":{"text":"a\"b } { c"},"nested":[1,{"k":"v"}]}]}"#;
        let mut scanner = StreamingActionScanner::new();
        let mut emitted = Vec::new();
        for ch in payload.chars() {
            let mut buf = [0u8; 4];
            scanner.feed(ch.encode_utf8(&mut buf), |v| emitted.push(v));
        }
        assert!(!scanner.halted());
        assert!(scanner.is_finished());
        assert_eq!(scanner.emitted_count(), 2);
        assert_eq!(
            emitted[0],
            json!({"click":{"target":{"point":{"x":0.5,"y":0.25}}}})
        );
        assert_eq!(
            emitted[1],
            json!({"type_text":{"text":"a\"b } { c"},"nested":[1,{"k":"v"}]})
        );

        scanner.reset();
        assert_eq!(scanner.emitted_count(), 0);
        assert!(!scanner.halted());
        assert!(!scanner.is_finished());

        let actions_payload = r#"{"actions":[{"id":1},{"id":2}]}"#;
        let mut actions = Vec::new();
        for byte in actions_payload.bytes() {
            let chunk = std::str::from_utf8(std::slice::from_ref(&byte)).unwrap();
            scanner.feed(chunk, |v| actions.push(v));
        }
        assert!(!scanner.halted());
        assert!(scanner.is_finished());
        assert_eq!(actions, vec![json!({"id":1}), json!({"id":2})]);
    }

    #[test]
    fn action_scanner_emits_immediately_before_array_closes() {
        let mut scanner = StreamingActionScanner::new();
        let mut emitted = Vec::new();
        scanner.feed(r#"{"steps":[{"wait":{"ms":10}},"#, |v| emitted.push(v));
        assert_eq!(emitted.len(), 1);
        assert_eq!(scanner.emitted_count(), 1);
        assert!(!scanner.is_finished());
        assert!(!scanner.halted());

        scanner.feed(r#"{"wait":{"ms":20}}"#, |v| emitted.push(v));
        assert_eq!(emitted.len(), 2);
        assert!(!scanner.is_finished());

        scanner.feed("]}", |v| emitted.push(v));
        assert_eq!(emitted.len(), 2);
        assert!(scanner.is_finished());
        assert!(!scanner.halted());
    }

    #[test]
    fn action_scanner_ignores_nested_keys_and_respects_for_key() {
        let payload = r#"{"meta":{"actions":[{"wrong":1}]},"note":"steps","steps":[{"ok":1}],"actions":[{"other":2}]}"#;
        let mut any = StreamingActionScanner::new();
        let mut out = Vec::new();
        any.feed(payload, |v| out.push(v));
        assert_eq!(out, vec![json!({"ok":1})]);

        let mut only_actions = StreamingActionScanner::for_key("actions");
        let mut actions = Vec::new();
        only_actions.feed(payload, |v| actions.push(v));
        assert_eq!(actions, vec![json!({"other":2})]);

        let escaped_key = r#"{"step\s":[{"wrong":1}],"steps":[{"ok":2}]}"#;
        any.reset();
        let mut escaped_out = Vec::new();
        any.feed(escaped_key, |v| escaped_out.push(v));
        assert_eq!(escaped_out, vec![json!({"ok":2})]);
    }

    #[test]
    fn action_scanner_halts_on_malformed_json_and_non_object_elements() {
        let mut scanner = StreamingActionScanner::new();
        let mut emitted = Vec::new();
        scanner.feed(r#"{"steps":[{"ok":1},{bad},{"after":2}]}"#, |v| {
            emitted.push(v)
        });
        assert_eq!(emitted, vec![json!({"ok":1})]);
        assert_eq!(scanner.emitted_count(), 1);
        assert!(scanner.halted());
        assert!(scanner.is_finished());

        // Subsequent deltas remain ignored until reset.
        scanner.feed(r#",{"ignored":3}]}"#, |v| emitted.push(v));
        assert_eq!(emitted.len(), 1);

        scanner.reset();
        let mut non_obj = Vec::new();
        scanner.feed(r#"{"actions":[123,{"after":1}]}"#, |v| non_obj.push(v));
        assert!(non_obj.is_empty());
        assert!(scanner.halted());
    }

    #[test]
    fn action_scanner_enforces_buffer_cap() {
        let mut scanner = StreamingActionScanner::new();
        let mut emitted = Vec::new();
        scanner.feed(r#"{"steps":[{"a":""#, |v| emitted.push(v));
        let fill = "x".repeat(MAX_ACTION_BUFFER_CHARS);
        scanner.feed(&fill, |v| emitted.push(v));
        scanner.feed(r#""},{"after":1}]}"#, |v| emitted.push(v));
        assert!(emitted.is_empty());
        assert_eq!(scanner.emitted_count(), 0);
        assert!(scanner.halted());
        assert!(scanner.is_finished());
    }

    #[test]
    fn say_scanner_decodes_escapes_and_split_surrogates_char_by_char() {
        let raw = r#"{"nested":{"say":"ignore"},"val":"say","say":"hi \"q\" \\ \n\t\r\b\f\/ \u0041 \uD83D\uDE00 \\\"kept\\\" 你好"}"#;
        let expected = serde_json::from_str::<Value>(raw).unwrap()["say"]
            .as_str()
            .unwrap()
            .to_owned();

        let mut scanner = StreamingSayScanner::new();
        let mut out = String::new();
        for ch in raw.chars() {
            let mut buf = [0u8; 4];
            scanner.feed(ch.encode_utf8(&mut buf), |delta| out.push_str(delta));
        }
        assert!(scanner.is_finished());
        assert_eq!(out, expected);
        assert_eq!(scanner.emitted_chars(), expected.chars().count());

        scanner.reset();
        assert!(!scanner.is_finished());
        assert_eq!(scanner.emitted_chars(), 0);
        assert_eq!(StreamingSayScanner::unescaped(r#"a\"b"#), "a\"b");
    }

    #[test]
    fn say_scanner_handles_lone_surrogates_invalid_unicode_and_how_to_holdback() {
        let mut scanner = StreamingSayScanner::new();
        let mut out = String::new();
        scanner.feed(r#"{"say":"\uD83DA\uDE00\uD83D\uD83D\uDE00\uD83D"}"#, |d| {
            out.push_str(d)
        });
        assert_eq!(out, "\u{FFFD}A\u{FFFD}\u{FFFD}😀\u{FFFD}");

        scanner.reset();
        let mut bad = String::new();
        scanner.feed(r#"{"say":"ok\u12ZGtail"}"#, |d| bad.push_str(d));
        assert_eq!(bad, "ok");
        assert!(scanner.is_finished());

        let mut held = StreamingSayScanner::with_holds_how_to(true);
        let mut suppressed = String::new();
        held.feed(r#"{"tells_how":true,"say":"secret"}"#, |d| {
            suppressed.push_str(d)
        });
        assert!(suppressed.is_empty());
        assert!(held.is_finished());

        held.reset();
        let mut allowed = String::new();
        held.feed(r#"{"tells_how":false,"say":"visible"}"#, |d| {
            allowed.push_str(d)
        });
        assert_eq!(allowed, "visible");

        // Non-string "say" stops cleanly.
        scanner.reset();
        let mut null_out = String::new();
        scanner.feed(r#"{"say":null}"#, |d| null_out.push_str(d));
        assert!(null_out.is_empty());
        assert!(scanner.is_finished());
    }

    #[test]
    fn say_scanner_enforces_max_chars() {
        let mut scanner = StreamingSayScanner::new();
        let mut out = String::new();
        scanner.feed(r#"{"say":""#, |d| out.push_str(d));
        let long = "a".repeat(MAX_SAY_CHARS + 16);
        scanner.feed(&long, |d| out.push_str(d));
        scanner.feed(r#""}"#, |d| out.push_str(d));
        assert_eq!(out.chars().count(), MAX_SAY_CHARS);
        assert_eq!(scanner.emitted_chars(), MAX_SAY_CHARS);
        assert!(scanner.is_finished());
    }
}
