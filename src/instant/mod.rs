//! Instant command grammar matched before any model call.
//!
//! Adapted from Freefall (`src/freefall/instant.py`, MIT license), extended for
//! Windows direct actions (`minimize`, `close`, `close tab`).

pub mod keys;
pub mod open_links;

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const REPEAT_WINDOW: Duration = Duration::from_secs(15);
pub const NOTCH_PX: i32 = 120;
pub const DEFAULT_NOTCHES: i32 = 3;
pub const MAX_NOTCHES: i32 = 30;
pub const MAX_OPEN_CHARS: usize = 200;
pub const MAX_APP_NAME_CHARS: usize = 60;
pub const MAX_TYPE_CHARS: usize = 2_000;
pub const PAGE_FRACTION: f64 = 0.85;
pub const MAX_PAGES: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseClickButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Open { target: String },
    Switch { target: String },
    Scroll { dx: i32, dy: i32, pages: f64 },
    RepeatScroll { dx: i32, dy: i32, scale: f64 },
    Press { keys: Vec<&'static str> },
    Click { button: MouseClickButton, count: u8 },
    Type { text: String },
    Minimize,
    Close,
    CloseTab,
}

#[derive(Clone, Copy, Debug)]
pub struct LastScroll {
    pub at: Instant,
    pub dx: i32,
    pub dy: i32,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InstantError {
    #[error("no screen frame yet")]
    NoFrame,
    #[error("point at what to click before running a bare click command")]
    NoPointer,
    #[error("{0}")]
    InvalidTarget(&'static str),
    #[error("open address exceeds {MAX_OPEN_CHARS} characters")]
    OpenTooLong,
}

/// Known web browsers on Windows (executable or window app name).
pub fn is_browser(app: Option<&str>) -> bool {
    let Some(app) = app else { return false };
    let mut name = app.trim().to_ascii_lowercase();
    if let Some(stripped) = name.strip_suffix(".exe") {
        name = stripped.to_owned();
    }
    let name = name.trim();
    const EXACT: &[&str] = &[
        "chrome",
        "msedge",
        "edge",
        "arc",
        "zen",
        "zen browser",
        "duckduckgo",
        "librewolf",
        "tor browser",
        "mullvad browser",
        "waterfox",
        "floorp",
        "vivaldi",
        "thorium",
        "yandex",
        "whale",
        "naver whale",
        "comet",
        "dia",
    ];
    if EXACT.contains(&name) {
        return true;
    }
    const FAMILIES: &[&str] = &[
        "google chrome",
        "chromium",
        "microsoft edge",
        "mozilla firefox",
        "firefox",
        "brave browser",
        "brave",
        "opera",
    ];
    FAMILIES.iter().any(|fam| {
        name == *fam
            || name
                .strip_prefix(fam)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

fn is_tasky(s: &str) -> bool {
    if s.chars().any(|c| matches!(c, ',' | ';' | ':' | '!' | '?')) {
        return true;
    }
    const CONNECTORS: &[&str] = &[
        "and", "then", "in", "into", "on", "onto", "to", "with", "for", "from", "at", "about",
        "after", "before", "until", "so", "that", "which", "if",
    ];
    s.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .any(|w| {
            let low = w.to_ascii_lowercase();
            CONNECTORS.contains(&low.as_str())
        })
}

fn starts_with_article(s: &str) -> bool {
    let first = s
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        first.as_str(),
        "a" | "an" | "the" | "my" | "some" | "this" | "that" | "new"
    )
}

fn strip_polite_prefix(input: &str) -> &str {
    let mut s = input.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        let next = if lower.starts_with("please ") {
            Some(&s[7..])
        } else if lower.starts_with("hey aries") && s.len() > 9 {
            let rest = &s[9..];
            rest.strip_prefix(',')
                .or_else(|| rest.strip_prefix(' '))
                .or_else(|| rest.strip_prefix('\t'))
        } else if lower.starts_with("aries") && s.len() > 5 {
            let rest = &s[5..];
            rest.strip_prefix(',')
                .or_else(|| rest.strip_prefix(' '))
                .or_else(|| rest.strip_prefix('\t'))
        } else if lower.starts_with("can you ") {
            Some(&s[8..])
        } else if lower.starts_with("could you ") {
            Some(&s[10..])
        } else {
            None
        };
        match next {
            Some(rest) => s = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ','),
            None => return s,
        }
    }
}

fn strip_please_suffix(input: &str) -> &str {
    let trimmed = input.trim_end();
    let lower = trimmed.to_ascii_lowercase();
    if let Some(pos) = lower.rfind(" please") {
        let tail = &lower[pos + 7..];
        if tail.bytes().all(|b| b == b'.' || b == b'!') {
            return trimmed[..pos].trim_end().trim_end_matches(',');
        }
    }
    trimmed
}

fn strip_quotes(s: &str) -> Option<&str> {
    let s = s.trim();
    let mut chars = s.chars();
    let first = chars.next()?;
    let last = s.chars().next_back()?;
    if s.len() >= 2
        && ((first == '"' && last == '"')
            || (first == '\'' && last == '\'')
            || (first == '“' && last == '”')
            || (first == '“' && last == '“'))
    {
        return Some(&s[first.len_utf8()..s.len() - last.len_utf8()]);
    }
    None
}

fn parse_word_num(word: &str) -> Option<i32> {
    match word {
        "a" | "one" | "1" => Some(1),
        "two" | "2" => Some(2),
        "three" | "3" => Some(3),
        "four" | "4" => Some(4),
        "five" | "5" => Some(5),
        other => other.parse::<i32>().ok(),
    }
}

fn is_valid_open_name(name: &str) -> bool {
    name.chars().all(|c| {
        c.is_alphanumeric() || matches!(c, ' ' | '_' | '.' | '\'' | '&' | '+' | '~' | '/' | '-')
    })
}

fn match_shortcut(low: &str) -> Option<&'static str> {
    match low {
        "find"
        | "find on page"
        | "find in page"
        | "find on this page"
        | "find in this page"
        | "find on the page"
        | "find in the page"
        | "open find"
        | "open find bar"
        | "open the find bar"
        | "show find"
        | "show find bar"
        | "show the find bar"
        | "search on this page"
        | "search on the page"
        | "search this page"
        | "search the page" => Some("find"),
        "back" | "go back" | "go back a page" => Some("back"),
        "forward" | "go forward" => Some("forward"),
        "reload" | "refresh" | "reload page" | "refresh page" | "reload the page"
        | "refresh the page" | "reload this page" | "refresh this page" => Some("reload"),
        "new tab" | "open new tab" | "open a new tab" => Some("new_tab"),
        "close tab" | "close the tab" | "close this tab" => Some("close_tab"),
        "undo" | "undo that" | "undo it" | "undo this" => Some("undo"),
        _ => None,
    }
}

/// Match a user phrase against the instant-command grammar. Returns `None` when
/// the phrase should fall through to saved memory or the model.
pub fn match_intent(
    text: &str,
    last_scroll: Option<LastScroll>,
    now: Instant,
    app: Option<&str>,
) -> Option<Intent> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.chars().count() > MAX_TYPE_CHARS + 16
    {
        return None;
    }
    let request = strip_please_suffix(strip_polite_prefix(trimmed));

    // Check `open <url>` before stripping trailing sentence punctuation.
    let req_lower = request.to_ascii_lowercase();
    if req_lower.starts_with("open ") {
        let rest = request[5..].trim();
        let quoted = strip_quotes(rest);
        if quoted.is_some() || !rest.chars().any(char::is_whitespace) {
            let candidate = quoted.unwrap_or(rest);
            let mut link = open_links::instant_link(candidate);
            if quoted.is_none()
                && rest.ends_with('.')
                && !rest.chars().any(|c| matches!(c, '/' | '#' | '?'))
                && link.as_deref().is_none_or(|l| !l.starts_with("https://"))
            {
                let retry = open_links::instant_link(&rest[..rest.len() - 1]);
                if retry.as_deref().is_some_and(|l| l.starts_with("https://")) {
                    link = retry;
                }
            }
            if let Some(target) = link {
                return Some(Intent::Open { target });
            }
        }
    }

    let normalized = request
        .replace('’', "'")
        .trim_end_matches([' ', '.', '!'])
        .trim()
        .to_owned();
    if normalized.is_empty() {
        return None;
    }
    let low = normalized.to_ascii_lowercase();
    let collapsed = low.split_whitespace().collect::<Vec<_>>().join(" ");

    // Split verb on any whitespace run.
    let (verb, rest) = match normalized.split_once(char::is_whitespace) {
        Some((v, r)) => (v.to_ascii_lowercase(), r.trim()),
        None => (low.clone(), ""),
    };

    // Exact window-control API commands.
    if matches!(
        collapsed.as_str(),
        "minimize"
            | "minimize this"
            | "minimize window"
            | "minimize this window"
            | "minimize the window"
            | "minimise"
            | "minimise this"
            | "minimise window"
            | "minimise this window"
            | "minimise the window"
    ) {
        return Some(Intent::Minimize);
    }
    if matches!(
        collapsed.as_str(),
        "close" | "close this" | "close window" | "close this window" | "close the window"
    ) {
        return Some(Intent::Close);
    }

    // Quoted words are literal text, never a shortcut.
    if !normalized
        .chars()
        .any(|c| matches!(c, '"' | '\'' | '“' | '”' | '‘' | '«' | '»'))
        && let Some(shortcut) = match_shortcut(&collapsed)
    {
        if shortcut == "close_tab" {
            return is_browser(app).then_some(Intent::CloseTab);
        }
        if shortcut != "undo" && !is_browser(app) {
            return None;
        }
        let keys = match shortcut {
            "find" => vec!["ctrl", "f"],
            "back" => vec!["alt", "left"],
            "forward" => vec!["alt", "right"],
            "reload" => vec!["ctrl", "r"],
            "new_tab" => vec!["ctrl", "t"],
            "undo" => vec!["ctrl", "z"],
            _ => return None,
        };
        return Some(Intent::Press { keys });
    }

    if verb == "type" && !rest.is_empty() {
        let body = if let Some(q) = strip_quotes(rest) {
            q
        } else {
            if starts_with_article(rest) || is_tasky(rest) {
                return None;
            }
            rest
        };
        if body.is_empty()
            || body.chars().count() > MAX_TYPE_CHARS
            || body.contains('\n')
            || body.chars().any(char::is_control)
        {
            return None;
        }
        return Some(Intent::Type {
            text: body.to_owned(),
        });
    }

    if verb == "open" && !rest.is_empty() {
        let mut name = rest;
        let name_low = name.to_ascii_lowercase();
        for prefix in ["the ", "my "] {
            if name_low.starts_with(prefix) {
                name = name[prefix.len()..].trim();
                break;
            }
        }
        for suffix in [" app", " application", " folder"] {
            if name.to_ascii_lowercase().ends_with(suffix) {
                name = name[..name.len() - suffix.len()].trim();
                break;
            }
        }
        let nl = name.to_ascii_lowercase();
        if name.is_empty()
            || name.chars().count() > MAX_APP_NAME_CHARS
            || name.split_whitespace().count() > 4
            || !is_valid_open_name(name)
            || starts_with_article(name)
            || is_tasky(name)
            || matches!(
                nl.as_str(),
                "tab"
                    | "window"
                    | "it"
                    | "this"
                    | "that"
                    | "up"
                    | "a new tab"
                    | "new tab"
                    | "file"
                    | "folder"
                    | "document"
                    | "page"
                    | "link"
                    | "email"
                    | "message"
                    | "menu"
                    | "dialog"
                    | "button"
                    | "panel"
                    | "drawer"
                    | "sidebar"
                    | "app"
                    | "application"
            )
        {
            return None;
        }
        return Some(Intent::Open {
            target: name.to_owned(),
        });
    }

    if let Some(intent) = match_scroll(&collapsed, last_scroll, now) {
        return Some(intent);
    }

    match collapsed.as_str() {
        "next tab"
        | "go to next tab"
        | "go to the next tab"
        | "switch to next tab"
        | "switch to the next tab" => {
            return Some(Intent::Press {
                keys: vec!["ctrl", "tab"],
            });
        }
        "previous tab"
        | "prev tab"
        | "go to previous tab"
        | "go to prev tab"
        | "go to the previous tab"
        | "go to the prev tab"
        | "switch to previous tab"
        | "switch to prev tab"
        | "switch to the previous tab"
        | "switch to the prev tab" => {
            return Some(Intent::Press {
                keys: vec!["ctrl", "shift", "tab"],
            });
        }
        "zoom in" => {
            return Some(Intent::Press {
                keys: vec!["ctrl", "="],
            });
        }
        "zoom out" => {
            return Some(Intent::Press {
                keys: vec!["ctrl", "-"],
            });
        }
        _ => {}
    }

    // Fast-path app switching: "switch to <app>", "go to <app>", "focus <app>".
    let switch_target = if let Some(t) = collapsed
        .strip_prefix("switch to ")
        .map(|_| normalized["switch to ".len()..].trim())
    {
        Some(t)
    } else if let Some(t) = collapsed
        .strip_prefix("go to ")
        .map(|_| normalized["go to ".len()..].trim())
    {
        Some(t)
    } else if verb == "focus" && !rest.is_empty() {
        Some(rest)
    } else {
        None
    };
    if let Some(raw_target) = switch_target {
        let mut name = raw_target;
        let name_low = name.to_ascii_lowercase();
        for prefix in ["the ", "my "] {
            if name_low.starts_with(prefix) {
                name = name[prefix.len()..].trim();
                break;
            }
        }
        for suffix in [" app", " application", " window"] {
            if name.to_ascii_lowercase().ends_with(suffix) {
                name = name[..name.len() - suffix.len()].trim();
                break;
            }
        }
        let nl = name.to_ascii_lowercase();
        if !name.is_empty()
            && name.chars().count() <= MAX_APP_NAME_CHARS
            && name.split_whitespace().count() <= 4
            && is_valid_open_name(name)
            && !starts_with_article(name)
            && !is_tasky(name)
            && !matches!(
                nl.as_str(),
                "tab"
                    | "window"
                    | "it"
                    | "this"
                    | "that"
                    | "app"
                    | "application"
                    | "next tab"
                    | "previous tab"
                    | "prev tab"
            )
        {
            return Some(Intent::Switch {
                target: name.to_owned(),
            });
        }
    }

    if verb == "press" && !rest.is_empty() {
        let mut chord = rest;
        if chord.to_ascii_lowercase().starts_with("the ") {
            chord = chord[4..].trim();
        }
        for suffix in [" key", " keys"] {
            if chord.to_ascii_lowercase().ends_with(suffix) {
                chord = chord[..chord.len() - suffix.len()].trim();
                break;
            }
        }
        let words: Vec<&str> = chord
            .split(|c: char| c == '+' || c.is_whitespace())
            .filter(|w| !w.is_empty())
            .collect();
        if words.is_empty() || words.len() > 5 {
            return None;
        }
        let keys = keys::parse_combo(&words.join("+"))?;
        return Some(Intent::Press { keys });
    }

    match collapsed.as_str() {
        "click" | "click here" | "click there" | "click it" | "click that" => {
            return Some(Intent::Click {
                button: MouseClickButton::Left,
                count: 1,
            });
        }
        "double click" | "double-click" | "double click here" | "double click there"
        | "double click it" | "double click that" | "double-click here" => {
            return Some(Intent::Click {
                button: MouseClickButton::Left,
                count: 2,
            });
        }
        "right click" | "right-click" | "right click here" | "right click there"
        | "right click it" | "right click that" | "right-click here" => {
            return Some(Intent::Click {
                button: MouseClickButton::Right,
                count: 1,
            });
        }
        _ => {}
    }

    if let Some(last) = last_scroll
        && now.saturating_duration_since(last.at) <= REPEAT_WINDOW
        && (last.dx != 0 || last.dy != 0)
    {
        if matches!(
            collapsed.as_str(),
            "again"
                | "once more"
                | "one more time"
                | "keep going"
                | "keep scrolling"
                | "scroll more"
                | "more"
        ) {
            return Some(Intent::RepeatScroll {
                dx: last.dx,
                dy: last.dy,
                scale: 1.0,
            });
        }
        if matches!(
            collapsed.as_str(),
            "a little more"
                | "little more"
                | "a tiny bit more"
                | "a bit more"
                | "bit more"
                | "a wee bit more"
        ) {
            return Some(Intent::RepeatScroll {
                dx: last.dx,
                dy: last.dy,
                scale: 0.5,
            });
        }
    }

    None
}

fn match_scroll(collapsed: &str, last_scroll: Option<LastScroll>, now: Instant) -> Option<Intent> {
    if collapsed == "page up" {
        return Some(Intent::Scroll {
            dx: 0,
            dy: 0,
            pages: -1.0,
        });
    }
    if collapsed == "page down" {
        return Some(Intent::Scroll {
            dx: 0,
            dy: 0,
            pages: 1.0,
        });
    }
    if matches!(
        collapsed,
        "another page"
            | "one more page"
            | "next page"
            | "another full page"
            | "another screen"
            | "another"
            | "another one"
    ) {
        if let Some(last) = last_scroll
            && now.saturating_duration_since(last.at) <= REPEAT_WINDOW
            && (last.dx != 0 || last.dy != 0)
        {
            return Some(Intent::RepeatScroll {
                dx: last.dx,
                dy: last.dy,
                scale: 1.0,
            });
        }
        if collapsed.starts_with("another")
            && !collapsed.contains("page")
            && !collapsed.contains("screen")
        {
            return None;
        }
        return Some(Intent::Scroll {
            dx: 0,
            dy: 0,
            pages: 1.0,
        });
    }

    let words: Vec<&str> = collapsed.split_whitespace().collect();
    if words.len() < 2 {
        return None;
    }
    let dir_verb = words[0];
    if !matches!(dir_verb, "scroll" | "go" | "move") {
        return None;
    }
    let sign = match words[1] {
        "down" => 1,
        "up" => -1,
        _ => return None,
    };
    let mut rest = &words[2..];
    if rest.first() == Some(&"by") {
        rest = &rest[1..];
    }
    if rest.is_empty() && dir_verb == "scroll" {
        return Some(Intent::Scroll {
            dx: 0,
            dy: sign * DEFAULT_NOTCHES * NOTCH_PX,
            pages: 0.0,
        });
    }
    let tail = rest.join(" ");
    // Page scrolls: "half a page", "2 pages", "a full page"
    if matches!(
        tail.as_str(),
        "half a page" | "half page" | "half of a page" | "half a screen"
    ) {
        return Some(Intent::Scroll {
            dx: 0,
            dy: 0,
            pages: f64::from(sign) * 0.5,
        });
    }
    if rest.len() >= 2
        && matches!(
            *rest.last().unwrap(),
            "page" | "pages" | "screen" | "screens"
        )
    {
        let mid = &rest[..rest.len() - 1];
        if mid.len() == 1 || (mid.len() == 2 && matches!(mid[1], "full" | "whole" | "entire")) {
            let n = parse_word_num(mid[0])?;
            if (1..=MAX_PAGES).contains(&n) {
                return Some(Intent::Scroll {
                    dx: 0,
                    dy: 0,
                    pages: f64::from(sign * n),
                });
            }
            return None;
        }
    }
    if dir_verb != "scroll" {
        return None;
    }
    let notches = match tail.as_str() {
        "a little" | "a bit" | "a little bit" => 1,
        "a lot" => 8,
        "more" => DEFAULT_NOTCHES,
        _ => {
            if rest.len() == 1
                || (rest.len() == 2 && matches!(rest[1], "times" | "notches" | "steps" | "lines"))
            {
                let n = rest[0].parse::<i32>().ok()?;
                if !(1..=MAX_NOTCHES).contains(&n) {
                    return None;
                }
                n
            } else {
                return None;
            }
        }
    };
    Some(Intent::Scroll {
        dx: 0,
        dy: sign * notches * NOTCH_PX,
        pages: 0.0,
    })
}

fn scaled_px(v: i32, k: f64) -> i32 {
    if v == 0 {
        return 0;
    }
    let mag = ((v.abs() as f64) * k).round().max(40.0) as i32;
    if v < 0 { -mag } else { mag }
}

/// Render an `Intent` into canonical Aries grammar command line(s) for a frame.
pub fn plan_lines(
    intent: &Intent,
    width: u32,
    height: u32,
    pointer: Option<(i32, i32)>,
) -> Result<Vec<String>, InstantError> {
    if width == 0 || height == 0 {
        return Err(InstantError::NoFrame);
    }
    let valid_pointer =
        pointer.filter(|&(x, y)| x >= 0 && y >= 0 && (x as u32) < width && (y as u32) < height);
    let (x, y) = valid_pointer.unwrap_or(((width / 2) as i32, (height / 2) as i32));
    Ok(match intent {
        Intent::Scroll { dx, dy, pages } => {
            let final_dy = if *pages != 0.0 {
                let mag = (pages.abs() * f64::from(height) * PAGE_FRACTION)
                    .round()
                    .max(f64::from(NOTCH_PX)) as i32;
                if *pages < 0.0 { -mag } else { mag }
            } else {
                *dy
            };
            vec![format!("scroll {x} {y} {dx} {final_dy}")]
        }
        Intent::RepeatScroll { dx, dy, scale } => {
            vec![format!(
                "scroll {x} {y} {} {}",
                scaled_px(*dx, *scale),
                scaled_px(*dy, *scale)
            )]
        }
        Intent::Press { keys } => vec![format!("press {}", keys.join("+"))],
        Intent::Type { text } => vec![format!("type {}", crate::grammar::quote(text))],
        Intent::Open { target } => {
            if let Some(err) = open_links::link_error(target) {
                return Err(InstantError::InvalidTarget(err));
            }
            if target.chars().count() > MAX_OPEN_CHARS {
                return Err(InstantError::OpenTooLong);
            }
            vec![format!("open {}", crate::grammar::quote(target))]
        }
        Intent::Switch { target } => {
            if target.chars().count() > MAX_APP_NAME_CHARS {
                return Err(InstantError::InvalidTarget("app name too long"));
            }
            vec![format!("focus {}", crate::grammar::quote(target))]
        }
        Intent::Click { button, count } => {
            let Some((px, py)) = valid_pointer else {
                return Err(InstantError::NoPointer);
            };
            if *count == 2 {
                vec![format!("double {px} {py}")]
            } else if *button == MouseClickButton::Right {
                vec![format!("click {px} {py} right")]
            } else if *button == MouseClickButton::Middle {
                vec![format!("click {px} {py} middle")]
            } else {
                vec![format!("click {px} {py}")]
            }
        }
        Intent::Minimize => vec!["minimize".into()],
        Intent::Close => vec!["close".into()],
        Intent::CloseTab => vec!["press ctrl+w".into()],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_all_required_instant_command_categories() {
        let now = Instant::now();
        assert_eq!(
            match_intent("Please scroll down 2.", None, now, None),
            Some(Intent::Scroll {
                dx: 0,
                dy: 2 * NOTCH_PX,
                pages: 0.0
            })
        );
        assert_eq!(
            match_intent("scroll up half a page", None, now, None),
            Some(Intent::Scroll {
                dx: 0,
                dy: 0,
                pages: -0.5
            })
        );
        assert_eq!(
            match_intent("next tab", None, now, Some("chrome.exe")),
            Some(Intent::Press {
                keys: vec!["ctrl", "tab"]
            })
        );
        assert_eq!(
            match_intent("previous tab", None, now, None),
            Some(Intent::Press {
                keys: vec!["ctrl", "shift", "tab"]
            })
        );
        assert_eq!(
            match_intent("zoom in", None, now, None),
            Some(Intent::Press {
                keys: vec!["ctrl", "="]
            })
        );
        assert_eq!(
            match_intent("press ctrl+shift+t", None, now, None),
            Some(Intent::Press {
                keys: vec!["ctrl", "shift", "t"]
            })
        );
        assert_eq!(
            match_intent("double click", None, now, None),
            Some(Intent::Click {
                button: MouseClickButton::Left,
                count: 2
            })
        );
        assert_eq!(
            match_intent("type hello world", None, now, None),
            Some(Intent::Type {
                text: "hello world".into()
            })
        );
        assert_eq!(
            match_intent("open Notepad", None, now, None),
            Some(Intent::Open {
                target: "Notepad".into()
            })
        );
        assert_eq!(
            match_intent("open example.com", None, now, None),
            Some(Intent::Open {
                target: "https://example.com".into()
            })
        );
        assert_eq!(
            match_intent("minimize this window", None, now, None),
            Some(Intent::Minimize)
        );
        assert_eq!(
            match_intent("close this", None, now, None),
            Some(Intent::Close)
        );
        assert_eq!(
            match_intent("close tab", None, now, Some("msedge.exe")),
            Some(Intent::CloseTab)
        );
        assert_eq!(
            match_intent("close tab", None, now, Some("notepad.exe")),
            None
        );
    }

    #[test]
    fn browser_shortcuts_and_tasky_phrases_stay_guarded() {
        let now = Instant::now();
        assert_eq!(match_intent("reload", None, now, Some("notepad.exe")), None);
        assert_eq!(
            match_intent("reload", None, now, Some("Google Chrome")),
            Some(Intent::Press {
                keys: vec!["ctrl", "r"]
            })
        );
        assert_eq!(
            match_intent("open settings and turn on dark mode", None, now, None),
            None
        );
        assert_eq!(match_intent("type a reply to Anna", None, now, None), None);
        assert_eq!(
            match_intent("type \"a reply to Anna\"", None, now, None),
            Some(Intent::Type {
                text: "a reply to Anna".into()
            })
        );
    }

    #[test]
    fn repeat_window_respects_fifteen_seconds() {
        let t0 = Instant::now();
        let last = LastScroll {
            at: t0,
            dx: 0,
            dy: 360,
        };
        assert_eq!(
            match_intent(
                "a little more",
                Some(last),
                t0 + Duration::from_secs(5),
                None
            ),
            Some(Intent::RepeatScroll {
                dx: 0,
                dy: 360,
                scale: 0.5
            })
        );
        assert_eq!(
            match_intent(
                "again",
                Some(last),
                t0 + REPEAT_WINDOW + Duration::from_millis(1),
                None
            ),
            None
        );
    }
}
