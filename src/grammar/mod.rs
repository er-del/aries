//! Streaming line-command parser and validation.
//!
//! Adapted from Freefall (`src/freefall/commands.py`, MIT license).

pub mod stream_guard;

pub use stream_guard::{Delta, StreamGuard};

use serde::{Deserialize, Serialize};

use crate::instant::{keys, open_links};

pub const GRID: u32 = 1000;
pub const MAX_WAIT_MS: u32 = 10_000;
pub const MAX_TYPE_CHARS: usize = 2_000;
pub const MAX_OPEN_CHARS: usize = 200;
pub const MAX_ELEMENT_ID: u32 = 100_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateSpace {
    #[default]
    Pixels,
    Norm1000,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementInfo {
    pub role: String,
    pub name: String,
    pub enabled: bool,
    pub protected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandKind {
    Move {
        x: i32,
        y: i32,
    },
    Click {
        x: i32,
        y: i32,
        button: String,
        count: u8,
    },
    Double {
        x: i32,
        y: i32,
    },
    Drag {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
    },
    Scroll {
        x: i32,
        y: i32,
        dx: i32,
        dy: i32,
    },
    Type {
        text: String,
    },
    Press {
        keys: Vec<String>,
    },
    Wait {
        ms: u32,
    },
    Open {
        target: String,
    },
    Minimize,
    Close,
    ElementPress {
        id: u32,
    },
    ElementType {
        id: u32,
        text: String,
    },
    ElementFocus {
        id: u32,
    },
    Done {
        summary: String,
    },
    Say {
        text: String,
    },
}

impl CommandKind {
    pub fn is_mutating(&self) -> bool {
        !matches!(
            self,
            Self::Move { .. } | Self::Wait { .. } | Self::Done { .. } | Self::Say { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub kind: CommandKind,
    pub raw: String,
    pub index: usize,
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejected {
    pub raw: String,
    pub reason: String,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Command(Command),
    Rejected(Rejected),
}

pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unquote(text: &str) -> String {
    let s = text.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\'') => out.push('\''),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        s.to_owned()
    }
}

fn unterminated_quote(text: &str) -> bool {
    let s = text.trim();
    let mut chars = s.chars();
    let Some(quote_ch) = chars.next() else {
        return false;
    };
    if quote_ch != '"' && quote_ch != '\'' {
        return false;
    }
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let _ = chars.next();
            continue;
        }
        if ch == quote_ch {
            return false;
        }
    }
    true
}

fn clean_line(line: &str) -> String {
    let translated: String = line
        .chars()
        .map(|c| match c {
            '“' | '”' | '„' => '"',
            '‘' | '’' => '\'',
            other => other,
        })
        .collect();
    let mut s = translated.trim();
    // Strip markdown bullets / numbering / leading backticks.
    let stripped_bullet = s.trim_start_matches(['-', '*', '•', '>', '`']);
    if stripped_bullet.len() < s.len() && stripped_bullet.starts_with(char::is_whitespace) {
        s = stripped_bullet.trim_start();
    } else if s.starts_with('`') {
        s = s.trim_start_matches('`');
    }
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0
        && let Some(after) = s[digits..]
            .strip_prefix(". ")
            .or_else(|| s[digits..].strip_prefix(") "))
    {
        s = after;
    }
    s = s.trim_end_matches('`').trim();
    // click(10, 20) -> click 10 20
    if let Some(open) = s.find('(')
        && s[..open]
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'_')
        && open > 0
        && let Some(close) = s.strip_suffix(';').unwrap_or(s).rfind(')')
        && close > open
        && close + 1 == s.strip_suffix(';').unwrap_or(s).len()
    {
        return format!("{} {}", &s[..open], s[open + 1..close].trim());
    }
    s.to_owned()
}

fn parse_nums(tokens: &[&str], count: usize) -> Option<Vec<i32>> {
    if tokens.len() < count {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for t in &tokens[..count] {
        let v: f64 = t.parse().ok()?;
        if !v.is_finite() || v < f64::from(i32::MIN) || v > f64::from(i32::MAX) {
            return None;
        }
        out.push(v.round() as i32);
    }
    Some(out)
}

pub fn grid_to_px(value: i32, size: u32) -> i32 {
    let v = value.clamp(0, (GRID - 1) as i32) as f64;
    let px = (v / f64::from(GRID) * f64::from(size)) as i32;
    px.clamp(0, (size.saturating_sub(1)) as i32)
}

pub fn parse_line(
    line: &str,
    bounds: Option<(u32, u32)>,
    index: usize,
    elements: Option<&std::collections::HashMap<u32, ElementInfo>>,
) -> Option<Parsed> {
    let s = clean_line(line);
    if s.is_empty() || s.starts_with('#') || s.starts_with("//") {
        return None;
    }
    let verb_len = s
        .bytes()
        .take_while(|b| b.is_ascii_alphabetic() || *b == b'_')
        .count();
    if verb_len == 0 {
        return None;
    }
    let verb_word = &s[..verb_len];
    let rest = s[verb_len..].trim();
    let verb_raw = verb_word.to_ascii_lowercase();
    let verb = match verb_raw.as_str() {
        "doubleclick" | "double_click" | "dblclick" => "double",
        "rightclick" | "right_click" => "click",
        "mouse_move" | "hover" => "move",
        "key" | "hotkey" | "keypress" => "press",
        "sleep" => "wait",
        "finish" => "done",
        "write" => "type",
        "minimise" => "minimize",
        other => other,
    };
    let known = matches!(
        verb,
        "move"
            | "click"
            | "double"
            | "drag"
            | "scroll"
            | "type"
            | "press"
            | "wait"
            | "open"
            | "minimize"
            | "close"
            | "focus"
            | "say"
            | "done"
    );
    if !known {
        return None;
    }
    let bad = |reason: String| {
        Some(Parsed::Rejected(Rejected {
            raw: s.clone(),
            reason,
            index,
        }))
    };
    let in_bounds = |x: i32, y: i32| match bounds {
        Some((w, h)) => x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h,
        None => x >= 0 && y >= 0,
    };

    // Element-ref commands: press #N, click #N, type #N "text", focus #N
    if verb == "focus" || (matches!(verb, "press" | "click" | "type") && rest.starts_with('#')) {
        let Some(after_hash) = rest.strip_prefix('#') else {
            return if verb_word.starts_with(|c: char| c.is_ascii_uppercase()) {
                None
            } else {
                bad(format!("{verb} needs #N"))
            };
        };
        let digits = after_hash
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits == 0 {
            return bad(format!("{verb} needs #N"));
        }
        let id: u32 = after_hash[..digits].parse().unwrap_or(0);
        if !(1..=MAX_ELEMENT_ID).contains(&id) {
            return bad(format!("no element #{id} in the table"));
        }
        let tail = after_hash[digits..].trim();
        let Some(table) = elements else {
            return bad("no element table this turn; use coordinates".into());
        };
        let Some(el) = table.get(&id) else {
            return bad(format!("no element #{id} in the table"));
        };
        if verb != "focus" && !el.enabled {
            return bad(format!("element #{id} is disabled"));
        }
        let kind = if verb == "focus" {
            if !tail.is_empty() {
                return bad("focus #N takes no options".into());
            }
            CommandKind::ElementFocus { id }
        } else if verb == "type" {
            let tail = tail.strip_prefix(':').unwrap_or(tail).trim();
            if !(tail.len() >= 2
                && ((tail.starts_with('"') && tail.ends_with('"'))
                    || (tail.starts_with('\'') && tail.ends_with('\''))))
            {
                return bad("type #N needs quoted text".into());
            }
            let text = unquote(tail);
            if text.is_empty() || text.chars().count() > MAX_TYPE_CHARS {
                return bad("invalid type text length".into());
            }
            CommandKind::ElementType { id, text }
        } else {
            if verb_raw == "rightclick" || verb_raw == "right_click" || !tail.is_empty() {
                return bad("press #N takes no options".into());
            }
            CommandKind::ElementPress { id }
        };
        return Some(Parsed::Command(Command {
            kind,
            raw: s,
            index,
            source: None,
        }));
    }

    match verb {
        "minimize" => {
            return Some(Parsed::Command(Command {
                kind: CommandKind::Minimize,
                raw: s,
                index,
                source: None,
            }));
        }
        "close" => {
            return Some(Parsed::Command(Command {
                kind: CommandKind::Close,
                raw: s,
                index,
                source: None,
            }));
        }
        "type" | "open" | "say" | "done" => {
            let quoted = rest.len() >= 2
                && ((rest.starts_with('"') && rest.ends_with('"'))
                    || (rest.starts_with('\'') && rest.ends_with('\'')));
            if !quoted && verb_word.starts_with(|c: char| c.is_ascii_uppercase()) {
                return None;
            }
            let body_raw = rest.strip_prefix(':').unwrap_or(rest).trim();
            if unterminated_quote(body_raw) {
                return bad("unterminated quoted string".into());
            }
            let text = unquote(body_raw);
            let kind = match verb {
                "type" => {
                    if text.is_empty() || text.chars().count() > MAX_TYPE_CHARS {
                        return bad("invalid type text length".into());
                    }
                    CommandKind::Type { text }
                }
                "open" => {
                    if text.trim().is_empty()
                        || text.chars().count() > MAX_OPEN_CHARS
                        || text.chars().any(char::is_control)
                    {
                        return bad("invalid open target".into());
                    }
                    if let Some(err) = open_links::link_error(&text) {
                        return bad(err.into());
                    }
                    CommandKind::Open { target: text }
                }
                "say" => CommandKind::Say { text },
                _ => CommandKind::Done { summary: text },
            };
            return Some(Parsed::Command(Command {
                kind,
                raw: s,
                index,
                source: None,
            }));
        }
        _ => {}
    }

    let tokens: Vec<&str> = rest
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .collect();

    let kind = match verb {
        "move" | "double" => {
            let Some(xy) = parse_nums(&tokens, 2) else {
                return if tokens
                    .first()
                    .is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit() || c == '-'))
                {
                    bad(format!("{verb} needs X Y"))
                } else {
                    None
                };
            };
            if !in_bounds(xy[0], xy[1]) {
                return bad(format!("point {},{} outside screenshot", xy[0], xy[1]));
            }
            if verb == "move" {
                CommandKind::Move { x: xy[0], y: xy[1] }
            } else {
                CommandKind::Double { x: xy[0], y: xy[1] }
            }
        }
        "click" => {
            let Some(xy) = parse_nums(&tokens, 2) else {
                return if tokens
                    .first()
                    .is_some_and(|t| t.starts_with(|c: char| c.is_ascii_digit() || c == '-'))
                {
                    bad("click needs X Y".into())
                } else {
                    None
                };
            };
            if !in_bounds(xy[0], xy[1]) {
                return bad(format!("point {},{} outside screenshot", xy[0], xy[1]));
            }
            let mut button = if verb_raw == "rightclick" || verb_raw == "right_click" {
                "right".to_owned()
            } else {
                "left".to_owned()
            };
            let mut count = 1u8;
            for &opt in &tokens[2..] {
                let low = opt.to_ascii_lowercase();
                if matches!(low.as_str(), "left" | "right" | "middle") {
                    button = low;
                } else if let Some(n) = low.strip_prefix('x')
                    && let Ok(parsed) = n.parse::<u8>()
                    && (1..=3).contains(&parsed)
                {
                    count = parsed;
                } else {
                    return bad(format!("unknown click option {opt:?}"));
                }
            }
            CommandKind::Click {
                x: xy[0],
                y: xy[1],
                button,
                count,
            }
        }
        "drag" => {
            let Some(v) = parse_nums(&tokens, 4) else {
                return bad("drag needs X1 Y1 X2 Y2".into());
            };
            if !in_bounds(v[0], v[1]) || !in_bounds(v[2], v[3]) {
                return bad("drag point outside screenshot".into());
            }
            CommandKind::Drag {
                x1: v[0],
                y1: v[1],
                x2: v[2],
                y2: v[3],
            }
        }
        "scroll" => {
            let Some(v) = parse_nums(&tokens, 4) else {
                return bad("scroll needs X Y DX DY".into());
            };
            if !in_bounds(v[0], v[1]) {
                return bad("scroll point outside screenshot".into());
            }
            CommandKind::Scroll {
                x: v[0],
                y: v[1],
                dx: v[2],
                dy: v[3],
            }
        }
        "press" => {
            if tokens.is_empty() {
                return bad("press needs KEY[+KEY]".into());
            }
            let joined = if rest.contains('+') {
                rest.chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            } else {
                tokens[0].to_owned()
            };
            let Some(combo) = keys::parse_combo(&joined) else {
                return bad(format!("unknown key in {rest:?}"));
            };
            CommandKind::Press {
                keys: keys::to_desktop_chord(&combo),
            }
        }
        "wait" => {
            let Some(v) = parse_nums(&tokens, 1) else {
                return bad("wait needs MS".into());
            };
            if v[0] < 0 || v[0] as u32 > MAX_WAIT_MS {
                return bad(format!("wait must be 0-{MAX_WAIT_MS} ms"));
            }
            CommandKind::Wait { ms: v[0] as u32 }
        }
        _ => return None,
    };

    Some(Parsed::Command(Command {
        kind,
        raw: s,
        index,
        source: None,
    }))
}

fn convert_norm1000(mut cmd: Command, width: u32, height: u32) -> Command {
    let source = cmd.raw.clone();
    cmd.kind = match cmd.kind {
        CommandKind::Move { x, y } => CommandKind::Move {
            x: grid_to_px(x, width),
            y: grid_to_px(y, height),
        },
        CommandKind::Double { x, y } => CommandKind::Double {
            x: grid_to_px(x, width),
            y: grid_to_px(y, height),
        },
        CommandKind::Click {
            x,
            y,
            button,
            count,
        } => CommandKind::Click {
            x: grid_to_px(x, width),
            y: grid_to_px(y, height),
            button,
            count,
        },
        CommandKind::Drag { x1, y1, x2, y2 } => CommandKind::Drag {
            x1: grid_to_px(x1, width),
            y1: grid_to_px(y1, height),
            x2: grid_to_px(x2, width),
            y2: grid_to_px(y2, height),
        },
        CommandKind::Scroll { x, y, dx, dy } => CommandKind::Scroll {
            x: grid_to_px(x, width),
            y: grid_to_px(y, height),
            dx,
            dy,
        },
        other => other,
    };
    cmd.source = Some(source);
    cmd
}

/// Incremental line-command parser: feeds streamed chunks and yields complete commands on `\n`.
pub struct LineParser {
    width: Option<u32>,
    height: Option<u32>,
    space: CoordinateSpace,
    buffer: String,
    count: usize,
    in_fence: bool,
    pub prose: Vec<String>,
}

impl LineParser {
    pub fn new(width: Option<u32>, height: Option<u32>, space: CoordinateSpace) -> Self {
        Self {
            width,
            height,
            space,
            buffer: String::new(),
            count: 0,
            in_fence: false,
            prose: Vec::new(),
        }
    }

    pub fn feed(
        &mut self,
        chunk: &str,
        elements: Option<&std::collections::HashMap<u32, ElementInfo>>,
    ) -> Vec<Parsed> {
        self.buffer.push_str(chunk);
        let mut out = Vec::new();
        while let Some(nl) = self.buffer.find('\n') {
            let line = self.buffer[..nl].to_owned();
            self.buffer.drain(..=nl);
            if let Some(item) = self.handle_line(&line, elements) {
                out.push(item);
            }
        }
        out
    }

    pub fn flush(
        &mut self,
        elements: Option<&std::collections::HashMap<u32, ElementInfo>>,
    ) -> Vec<Parsed> {
        let line = std::mem::take(&mut self.buffer);
        if line.trim().is_empty() {
            return Vec::new();
        }
        self.handle_line(&line, elements).into_iter().collect()
    }

    fn handle_line(
        &mut self,
        line: &str,
        elements: Option<&std::collections::HashMap<u32, ElementInfo>>,
    ) -> Option<Parsed> {
        let stripped = line.trim();
        let effective = if stripped.starts_with("```") {
            self.in_fence = !self.in_fence;
            let rest = stripped.trim_start_matches('`').trim();
            if rest.is_empty()
                || rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return None;
            }
            rest
        } else {
            line
        };
        let bounds = match self.space {
            CoordinateSpace::Norm1000 => Some((GRID + 1, GRID + 1)),
            CoordinateSpace::Pixels => self.width.zip(self.height),
        };
        let parsed = parse_line(effective, bounds, self.count, elements)?;
        self.count += 1;
        let parsed = match (parsed, self.space, self.width.zip(self.height)) {
            (Parsed::Command(cmd), CoordinateSpace::Norm1000, Some((w, h))) => {
                Parsed::Command(convert_norm1000(cmd, w, h))
            }
            (other, _, _) => other,
        };
        Some(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_lenient_lines_and_converts_norm1000() {
        let mut p = LineParser::new(Some(1920), Some(1080), CoordinateSpace::Norm1000);
        assert!(p.feed("- click(500, ", None).is_empty());
        let first = p.feed("250)\n```text\n1. press ctrl+s\n```\n", None);
        assert_eq!(first.len(), 2);
        assert!(matches!(
            &first[0],
            Parsed::Command(Command {
                kind: CommandKind::Click {
                    x: 960,
                    y: 270,
                    button,
                    count: 1
                },
                ..
            }) if button == "left"
        ));
        assert!(matches!(
            &first[1],
            Parsed::Command(Command {
                kind: CommandKind::Press { keys },
                ..
            }) if keys == &["Ctrl".to_owned(), "s".to_owned()]
        ));
    }

    #[test]
    fn validates_element_refs_and_smart_quotes() {
        let mut table = std::collections::HashMap::new();
        table.insert(
            7,
            ElementInfo {
                role: "button".into(),
                name: "Send".into(),
                enabled: true,
                protected: false,
            },
        );
        table.insert(
            8,
            ElementInfo {
                role: "button".into(),
                name: "Disabled".into(),
                enabled: false,
                protected: false,
            },
        );
        assert!(matches!(
            parse_line("type #7 “hello”", None, 0, Some(&table)),
            Some(Parsed::Command(Command {
                kind: CommandKind::ElementType { id: 7, text },
                ..
            })) if text == "hello"
        ));
        assert!(matches!(
            parse_line("press #8", None, 0, Some(&table)),
            Some(Parsed::Rejected(_))
        ));
        assert!(matches!(
            parse_line("press #9", None, 0, Some(&table)),
            Some(Parsed::Rejected(_))
        ));
    }
}
