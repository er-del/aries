//! Canonical key names and combo parsing for Windows.
//!
//! Adapted from Freefall (`src/freefall/act/keys.py`, MIT license).

pub const MODIFIERS: &[&str] = &[
    "ctrl", "alt", "shift", "win", "rctrl", "ralt", "rshift", "rwin",
];

const KNOWN_KEYS: &[&str] = &[
    // letters
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    // digits
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    // punctuation
    "=",
    "+",
    "-",
    "]",
    "[",
    "'",
    ";",
    "\\",
    ",",
    "/",
    ".",
    "`",
    // named keys
    "enter",
    "tab",
    "space",
    "backspace",
    "delete",
    "escape",
    "home",
    "end",
    "pageup",
    "pagedown",
    "left",
    "right",
    "up",
    "down",
    "capslock",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
    "volumeup",
    "volumedown",
    "mute",
    // modifiers
    "ctrl",
    "alt",
    "shift",
    "win",
    "rctrl",
    "ralt",
    "rshift",
    "rwin",
];

pub fn normalize_key(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let mapped = match lower.as_str() {
        "control" | "ctl" | "⌃" => "ctrl",
        "rightcontrol" | "rightctrl" => "rctrl",
        "option" | "opt" | "⌥" | "menu" => "alt",
        "rightalt" | "rightoption" => "ralt",
        "⇧" => "shift",
        "rightshift" => "rshift",
        "cmd" | "command" | "meta" | "super" | "windows" | "⌘" => "win",
        "rightwin" | "rightcmd" => "rwin",
        "return" | "ret" | "↩" => "enter",
        "esc" => "escape",
        "bksp" => "backspace",
        "del" | "forwarddelete" => "delete",
        "pgup" | "page_up" => "pageup",
        "pgdn" | "page_down" => "pagedown",
        "arrowleft" => "left",
        "arrowright" => "right",
        "arrowup" => "up",
        "arrowdown" => "down",
        "spacebar" => "space",
        "minus" => "-",
        "equal" | "equals" => "=",
        "plus" => "+",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "backslash" => "\\",
        "semicolon" => ";",
        "quote" => "'",
        "backtick" | "grave" => "`",
        other => other,
    };
    KNOWN_KEYS.iter().copied().find(|&k| k == mapped)
}

pub fn is_modifier(key: &str) -> bool {
    MODIFIERS.contains(&key)
}

/// Convert a combo string such as `"ctrl+shift+t"` or `"ctrl++"` into canonical key names.
pub fn parse_combo(combo: &str) -> Option<Vec<&'static str>> {
    let text = combo.trim();
    if text.is_empty() || text == "+" {
        return None;
    }
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut parts: Vec<&str> = compact.split('+').collect();
    // "ctrl++" means ctrl and "+"; treat the trailing empty segment as "+".
    if compact.ends_with("++") && parts.len() >= 2 {
        parts.pop();
        if let Some(last) = parts.last_mut()
            && last.is_empty()
        {
            *last = "+";
        }
    }
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() {
            return None;
        }
        out.push(normalize_key(part)?);
    }
    (!out.is_empty()).then_some(out)
}

/// Map canonical lowercase key names to the capitalized names used by `aries::control::Action::Key`.
pub fn to_desktop_chord(keys: &[&str]) -> Vec<String> {
    keys.iter()
        .map(|k| match *k {
            "ctrl" => "Ctrl".into(),
            "rctrl" => "Ctrl".into(),
            "alt" | "ralt" => "Alt".into(),
            "shift" | "rshift" => "Shift".into(),
            "win" | "rwin" => "Meta".into(),
            "enter" => "Enter".into(),
            "tab" => "Tab".into(),
            "space" => "Space".into(),
            "backspace" => "Backspace".into(),
            "delete" => "Delete".into(),
            "escape" => "Escape".into(),
            "home" => "Home".into(),
            "end" => "End".into(),
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            "left" => "Left".into(),
            "right" => "Right".into(),
            "up" => "Up".into(),
            "down" => "Down".into(),
            other if other.starts_with('f') && other.len() > 1 => other.to_ascii_uppercase(),
            other => other.to_owned(),
        })
        .collect()
}
